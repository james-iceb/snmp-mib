use num::Num;
use winnow::{
    branch::alt,
    bytes::{one_of, tag, take_till1},
    character::{
        alpha1, alphanumeric1, digit1, hex_digit1, multispace0, multispace1, not_line_ending,
    },
    combinator::{eof, opt, peek},
    multi::{many0, many1},
    sequence::{delimited, terminated},
    IResult, Parser,
};

/// Parse whitespace or comments and throw them away. Does *not* match zero length.
pub(crate) fn ws_or_comment(input: &str) -> IResult<&str, ()> {
    let white = || multispace1.value(());
    let comment = || (tag("--"), not_line_ending).value(());
    alt((comment(), white())).value(()).parse_next(input)
}

/// Wrap a non-punctuation parser to eat trailing whitespace.
///
/// The entire parser is written with the invariant that whitespace and comments are always
/// stripped off the stream *after* each parsed item -- in other words, every parser leaves the
/// remaining string starting with something that is *not* whitespace or comment.
///
/// This whitespace eater is used for non-punctuation instead of `ptok` as it requires either some
/// amount of whitespace or comments (which it discards), or punctuation or EOF (which it does not
/// consume) after the token. This prevents the problem of `ptok(tag("FOO"))` successfully matching
/// `"FOObar"`, for example, when `FOO` is a keyword and `bar` is an identifier.
pub(crate) fn tok<'a, F, O>(inner: F) -> impl Parser<&'a str, O, winnow::error::Error<&'a str>>
where
    F: Parser<&'a str, O, winnow::error::Error<&'a str>>,
{
    let punc = peek(one_of(".,;:()[]{}<>=|")).value(());
    let end = eof.value(());
    let del = alt((many1(ws_or_comment).map(|_: ()| ()), punc, end));
    terminated(inner, del)
}

pub(crate) fn kw(word: &'static str) -> impl Fn(&str) -> IResult<&str, &str> {
    move |input| tok(tag(word)).parse_next(input)
}

/// Wrap a punctuation parser to eat trailing whitespace.
///
/// The entire parser is written with the invariant that whitespace and comments are always
/// stripped off the stream *after* each parsed item -- in other words, every parser leaves the
/// remaining string starting with something that is *not* whitespace or comment.
///
/// This whitespace eater is used for punctuation instead of `tok` as it will accept zero-length
/// whitespace or comments after the token.
pub(crate) fn ptok<'a, F, O>(inner: F) -> impl Parser<&'a str, O, winnow::error::Error<&'a str>>
where
    F: Parser<&'a str, O, winnow::error::Error<&'a str>>,
{
    terminated(inner, many0(ws_or_comment).map(|_: ()| ()))
}

/// Parse a MIB identifier.
pub(crate) fn identifier(input: &str) -> IResult<&str, &str> {
    tok((
        alpha1,
        many0(alt((alphanumeric1, tag("-")))).map(|_: ()| ()),
    )
        .recognize())
    .parse_next(input)
}

pub(crate) fn sym(sym: &'static str) -> impl Fn(&str) -> IResult<&str, &str> {
    move |input| ptok(tag(sym)).parse_next(input)
}

/// Parse a double-quoted string.
///
/// String may potentially span many lines, as is common in MIB definitions. Does not currently
/// support escaped close-quote.
pub(crate) fn quoted_string(input: &str) -> IResult<&str, &str> {
    delimited(
        tag("\""),
        opt(take_till1("\"")).map(|s| s.unwrap_or("")),
        tok(tag("\"")),
    )
    .parse_next(input)
}

pub(crate) fn signed<T>(input: &str) -> IResult<&str, T>
where
    T: Num,
{
    let dec = tok((tag("-"), digit1).recognize());
    alt((dec.verify_map(|t| T::from_str_radix(t, 10).ok()), unsigned)).parse_next(input)
}

pub(crate) fn unsigned<T>(input: &str) -> IResult<&str, T>
where
    T: Num,
{
    let dec = digit1.verify_map(|t| T::from_str_radix(t, 10).ok());
    let hex = delimited(
        tag("'"),
        many1(delimited(multispace0, hex_digit1, multispace0)),
        (one_of('\''), one_of("Hh")),
    )
    .verify_map(|t: Vec<&str>| T::from_str_radix(&t.join(""), 16).ok());
    let bin = delimited(
        tag("'"),
        many1(delimited(multispace0, one_of("01"), multispace0)),
        (one_of('\''), one_of("Bb")),
    )
    .verify_map(|t: Vec<char>| T::from_str_radix(&t.into_iter().collect::<String>(), 2).ok());
    tok(alt((dec, hex, bin))).parse_next(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    macro_rules! parse_ok {
        ($parser:expr, $case:literal, $val:expr) => {
            assert_eq!($parser($case), Ok(("", $val)))
        };
    }

    macro_rules! parse_fail {
        ($parser:expr, $case:literal) => {
            assert!($parser($case).is_err())
        };
    }

    #[test]
    fn signed_number() {
        parse_ok!(signed::<u8>, "123", 123);
        parse_ok!(signed::<i8>, "-123", -123);

        parse_ok!(signed, "'ff'h", 255);
        parse_ok!(signed, "'1100'b", 0xC);

        parse_ok!(signed, "'01 ff'h", 0x1FF);
        parse_ok!(signed, "'0001 1111'b", 0x1F);

        parse_ok!(signed, "'  01 ff 'h", 0x1FF);
        parse_ok!(signed, "'   0001 1111 'b", 0x1F);
    }

    #[test]
    fn unsigned_number() {
        parse_ok!(unsigned::<u8>, "123", 123);
        parse_fail!(unsigned::<u8>, "-123");

        parse_ok!(unsigned, "'ff'h", 255);
        parse_ok!(unsigned, "'1100'b", 0xC);

        parse_ok!(unsigned, "'01 ff'h", 0x1FF);
        parse_ok!(unsigned, "'0001 1111'b", 0x1F);

        parse_ok!(unsigned, "'  01 ff 'h", 0x1FF);
        parse_ok!(unsigned, "'   0001 1111 'b", 0x1F);
    }

    #[test]
    fn quoted_strings() {
        parse_ok!(quoted_string, r#""foo ""#, "foo ");
        parse_ok!(quoted_string, r#"" foo""#, " foo");
        parse_ok!(quoted_string, r#"" foo ""#, " foo ");
        parse_ok!(quoted_string, r#""foo""#, "foo");
    }
}
