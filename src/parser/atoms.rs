use crate::parser::WResult;
use num_traits::Num;
use winnow::{
    ascii::{
        alpha1, alphanumeric1, digit1, hex_digit1, multispace0, multispace1, till_line_ending,
    },
    combinator::{alt, delimited, eof, peek, repeat, terminated},
    token::{literal, one_of, take_till},
    Parser,
};

/// Parse whitespace or comments and throw them away. Does *not* match zero length.
pub(crate) fn ws_or_comment(input: &mut &str) -> WResult<()> {
    let white = || multispace1.value(());
    let comment = || (literal("--"), till_line_ending).value(());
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
/// consume) after the token. This prevents the problem of `ptok(literal("FOO"))` successfully matching
/// `"FOObar"`, for example, when `FOO` is a keyword and `bar` is an identifier.
pub(crate) fn tok<'a, F, O>(inner: F) -> impl Parser<&'a str, O, winnow::error::ContextError>
where
    F: Parser<&'a str, O, winnow::error::ContextError>,
{
    const PUNC: &[char] = &[
        '.', ',', ';', ':', '(', ')', '[', ']', '{', '}', '<', '>', '=', '|',
    ];

    let punc = peek(one_of(PUNC)).void();
    let end = eof.void();
    let del = alt((repeat(1.., ws_or_comment).map(|_: ()| ()), punc, end));
    terminated(inner, del)
}

pub(crate) fn kw<'a>(word: &'a str) -> impl Fn(&mut &'a str) -> WResult<&'a str> {
    move |input| tok(literal(word)).parse_next(input)
}

/// Wrap a punctuation parser to eat trailing whitespace.
///
/// The entire parser is written with the invariant that whitespace and comments are always
/// stripped off the stream *after* each parsed item -- in other words, every parser leaves the
/// remaining string starting with something that is *not* whitespace or comment.
///
/// This whitespace eater is used for punctuation instead of `tok` as it will accept zero-length
/// whitespace or comments after the token.
pub(crate) fn ptok<'a, F, O>(inner: F) -> impl Parser<&'a str, O, winnow::error::ContextError>
where
    F: Parser<&'a str, O, winnow::error::ContextError>,
{
    terminated(inner, repeat(0.., ws_or_comment).map(|_: ()| ()))
}

/// Parse a MIB identifier.
pub(crate) fn identifier<'a>(input: &mut &'a str) -> WResult<&'a str> {
    tok((
        alpha1,
        repeat(0.., alt((alphanumeric1, literal("-")))).map(|_: ()| ()),
    )
        .take())
    .parse_next(input)
}

pub(crate) fn sym<'a>(sym: &'a str) -> impl Fn(&mut &'a str) -> WResult<&'a str> {
    move |input| ptok(literal(sym)).parse_next(input)
}

/// Parse a double-quoted string.
///
/// String may potentially span many lines, as is common in MIB definitions. Does not currently
/// support escaped close-quote.
pub(crate) fn quoted_string<'a>(input: &mut &'a str) -> WResult<&'a str> {
    delimited('"', take_till(0.., '"'), tok('"')).parse_next(input)
}

pub(crate) fn signed<T>(input: &mut &str) -> WResult<T>
where
    T: Num,
{
    let dec = tok((literal("-"), digit1).take());
    alt((dec.verify_map(|t| T::from_str_radix(t, 10).ok()), unsigned)).parse_next(input)
}

pub(crate) fn unsigned<T>(input: &mut &str) -> WResult<T>
where
    T: Num,
{
    let dec = digit1.verify_map(|t| T::from_str_radix(t, 10).ok());
    let hex = delimited(
        literal("'"),
        repeat(1.., delimited(multispace0, hex_digit1, multispace0)),
        (one_of('\''), one_of(['H', 'h'])),
    )
    .verify_map(|t: Vec<&str>| T::from_str_radix(&t.join(""), 16).ok());
    let bin = delimited(
        literal("'"),
        repeat(1.., delimited(multispace0, one_of(['0', '1']), multispace0)),
        (one_of('\''), one_of(['B', 'b'])),
    )
    .verify_map(|t: Vec<char>| T::from_str_radix(&t.into_iter().collect::<String>(), 2).ok());
    tok(alt((dec, hex, bin))).parse_next(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    macro_rules! parse_ok {
        ($parser:expr, $case:literal, $val:expr) => {{
            let mut input = $case;
            let result = ($parser)(&mut input).expect("parse failed");
            assert_eq!(result, $val);
            assert_eq!(input, "");
        }};
    }

    macro_rules! parse_fail {
        ($parser:expr, $case:literal) => {{
            let mut input = $case;
            assert!(($parser)(&mut input).is_err());
        }};
    }

    #[test]
    fn signed_number() {
        parse_ok!(signed::<u8>, "123", 123);
        parse_ok!(signed::<i8>, "-123", -123);

        parse_ok!(signed::<i32>, "'ff'h", 255);
        parse_ok!(signed::<i8>, "'1100'b", 0xC);

        parse_ok!(signed::<i32>, "'01 ff'h", 0x1FF);
        parse_ok!(signed::<i8>, "'0001 1111'b", 0x1F);

        parse_ok!(signed::<i32>, "'  01 ff 'h", 0x1FF);
        parse_ok!(signed::<i8>, "'   0001 1111 'b", 0x1F);
    }

    #[test]
    fn unsigned_number() {
        parse_ok!(unsigned::<u8>, "123", 123);
        parse_fail!(unsigned::<u8>, "-123");

        parse_ok!(unsigned::<u8>, "'ff'h", 255);
        parse_ok!(unsigned::<u8>, "'1100'b", 0xC);

        parse_ok!(unsigned::<u32>, "'01 ff'h", 0x1FF);
        parse_ok!(unsigned::<u8>, "'0001 1111'b", 0x1F);

        parse_ok!(unsigned::<u32>, "'  01 ff 'h", 0x1FF);
        parse_ok!(unsigned::<u8>, "'   0001 1111 'b", 0x1F);
    }

    #[test]
    fn quoted_strings() {
        parse_ok!(quoted_string, r#""foo ""#, "foo ");
        parse_ok!(quoted_string, r#"" foo""#, " foo");
        parse_ok!(quoted_string, r#"" foo ""#, " foo ");
        parse_ok!(quoted_string, r#""foo""#, "foo");
    }
}
