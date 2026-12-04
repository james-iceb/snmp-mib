use std::collections::HashMap;

use crate::parser::asn_type::asn_type;
use crate::parser::atoms::{identifier, kw, quoted_string, sym, tok, unsigned};
use crate::parser::{ModuleDecl, ObjectTypeDetails, RawOidExpr, TableIndexing};

use winnow::{
    ascii::till_line_ending,
    combinator::{
        alt, delimited, not, opt, preceded, repeat, repeat_till, separated, separated_pair,
        terminated,
    },
    token::{literal, take_till},
    PResult, Parser as _,
};

/// Parse an OID expression.
///
/// This requires that every entry in the definition except the first either be a plain integer, or
/// a name with an associated integer like `dod(2)`.
fn oid_expr(input: &mut &str) -> PResult<RawOidExpr> {
    let oid_elem = || {
        alt((
            unsigned::<u32>,
            delimited((identifier, sym("(")), unsigned::<u32>, sym(")")),
        ))
    };

    delimited(
        sym("{"),
        alt((
            (identifier, repeat(0.., oid_elem()))
                .map(|(name, frag): (&str, Vec<u32>)| (Some(name), frag)),
            repeat(1.., oid_elem()).map(|frag: Vec<u32>| (None, frag)),
        )),
        sym("}"),
    )
    .map(|(name, frag)| RawOidExpr {
        parent: name.unwrap_or("").to_string(),
        fragment: frag.into(),
    })
    .parse_next(input)
}

/// Parse a `STATUS` stanza in an SMI macro.
fn macro_status<'a>(input: &mut &'a str) -> PResult<&'a str> {
    preceded(
        kw("STATUS"),
        tok(alt((
            literal("mandatory"),
            literal("optional"),
            literal("current"),
            literal("deprecated"),
            literal("obsolete"),
        ))),
    )
    .parse_next(input)
}

/// Parse a `DESCRIPTION` stanza in an SMI macro.
fn macro_description<'a>(input: &mut &'a str) -> PResult<&'a str> {
    preceded(kw("DESCRIPTION"), quoted_string).parse_next(input)
}

/// Parse a `REFERENCE` stanza in an SMI macro.
fn macro_reference<'a>(input: &mut &'a str) -> PResult<Option<&'a str>> {
    opt(preceded(kw("REFERENCE"), quoted_string)).parse_next(input)
}

/// Parse a `DEFVAL` stanza in an SMI macro.
fn macro_defval<'a>(input: &mut &'a str) -> PResult<&'a str> {
    let defval_val = alt((
        delimited(sym("{"), take_till(1.., '}'), sym("}")),
        (sym("{"), sym("}")).value(""),
        take_till(1.., '}'),
    ));
    preceded(kw("DEFVAL"), delimited(sym("{"), defval_val, sym("}"))).parse_next(input)
}

/// Parse an access specifier.
///
/// Depending on which macro it occurs in, only certain subsets of specifiers are grammatically
/// valid by the standard, but that is ignored here and this parser is used universally to accept
/// any allowed specifiers from every macro defined in SMI.
fn access_specifier<'a>(input: &mut &'a str) -> PResult<&'a str> {
    tok(alt((
        literal("accessible-for-notify"),
        literal("not-accessible"),
        literal("not-implemented"),
        literal("read-create"),
        literal("read-only"),
        literal("read-write"),
    )))
    .parse_next(input)
}

/// Parse an `IMPORTS` stanza.
///
/// Order and structure is not preserved; the parsed result contains a hash with a key for each
/// imported name, and associated value the name of the module from which it was imported.
pub(crate) fn imports(input: &mut &str) -> PResult<ModuleDecl> {
    let import = separated_pair(
        separated(1.., identifier, sym(",")).map(|v: Vec<&str>| v),
        kw("FROM"),
        identifier,
    )
    .map(|(names, source_module)| {
        names
            .into_iter()
            .map(|name| (name, source_module))
            .collect::<Vec<_>>()
    });

    delimited(kw("IMPORTS"), repeat(1.., import), opt(sym(";")))
        .map(|many: Vec<Vec<(&str, &str)>>| {
            let imported_names = many
                .into_iter()
                .flatten()
                .map(|(i, m)| (i.to_string(), m.to_string()))
                .collect::<HashMap<_, _>>();
            ModuleDecl::Imports(imported_names)
        })
        .parse_next(input)
}

/// Parse and discard an `EXPORTS` stanza.
///
/// Successful parse always produces a `ModuleDecl::Irrelevant`.
pub(crate) fn exports(input: &mut &str) -> PResult<ModuleDecl> {
    delimited(
        kw("EXPORTS"),
        separated(1.., identifier, sym(",")).map(|v: Vec<&str>| v),
        sym(";"),
    )
    .value(ModuleDecl::Irrelevant)
    .parse_next(input)
}

/// Parse a `MODULE-IDENTITY` macro.
pub(crate) fn module_identity(input: &mut &str) -> PResult<ModuleDecl> {
    let revision = (kw("REVISION"), quoted_string, macro_description);

    (
        identifier,
        kw("MODULE-IDENTITY"),
        preceded(kw("LAST-UPDATED"), quoted_string),
        preceded(kw("ORGANIZATION"), quoted_string),
        preceded(kw("CONTACT-INFO"), quoted_string),
        macro_description,
        repeat(0.., revision).map(|v: Vec<_>| v),
        sym("::="),
        oid_expr,
    )
        .map(
            |t| {
                ModuleDecl::ModuleIdentity(t.0.to_string(), t.8)
            },
        )
        .parse_next(input)
}

/// Parse a `TEXTUAL-CONVENTION` macro.
pub(crate) fn textual_convention(input: &mut &str) -> PResult<ModuleDecl> {
    (
        identifier,
        sym("::="),
        kw("TEXTUAL-CONVENTION"),
        opt(preceded(kw("DISPLAY-HINT"), quoted_string)),
        macro_status,
        macro_description,
        macro_reference,
        preceded(kw("SYNTAX"), asn_type),
    )
        .map(|t| ModuleDecl::TextualConvention(t.0.to_string(), t.7))
        .parse_next(input)
}

/// Parse a plain OID definition (one defined in ASN.1 without an SMI macro).
pub(crate) fn plain_oid_def(input: &mut &str) -> PResult<ModuleDecl> {
    (
        identifier,
        kw("OBJECT"),
        kw("IDENTIFIER"),
        sym("::="),
        oid_expr,
    )
        .map(|t| ModuleDecl::PlainOidDef(t.0.to_string(), t.4))
        .parse_next(input)
}

/// Parse a plain type definition (one defined in ASN.1 without an SMI macro).
pub(crate) fn plain_type_def(input: &mut &str) -> PResult<ModuleDecl> {
    (identifier, sym("::="), asn_type)
        .map(|t| ModuleDecl::PlainTypeDef(t.0.to_string(), t.2))
        .parse_next(input)
}

/// Parse an `OBJECT-IDENTITY` macro.
pub(crate) fn object_identity(input: &mut &str) -> PResult<ModuleDecl> {
    (
        identifier,
        kw("OBJECT-IDENTITY"),
        macro_status,
        macro_description,
        macro_reference,
        sym("::="),
        oid_expr,
    )
        .map(|t| ModuleDecl::ObjectIdentity(t.0.to_string(), t.6))
        .parse_next(input)
}

/// Parse an `OBJECT-TYPE` macro.
pub(crate) fn object_type(input: &mut &str) -> PResult<ModuleDecl> {
    let index = preceded(
        kw("INDEX"),
        delimited(
            sym("{"),
            separated(1.., (opt(kw("IMPLIED")), identifier), sym(",")),
            sym("}"),
        ),
    )
    .map(|cols: Vec<(Option<&str>, &str)>| {
        TableIndexing::Index(
            cols.into_iter()
                .map(|(implied, ident)| (ident.to_string(), implied.is_some()))
                .collect(),
        )
    });
    let augments = preceded(kw("AUGMENTS"), delimited(sym("{"), identifier, sym("}")))
        .map(|id| TableIndexing::Augments(id.to_string()));
    (
        identifier,
        kw("OBJECT-TYPE"),
        preceded(kw("SYNTAX"), asn_type),
        opt(preceded(kw("UNITS"), quoted_string)),
        preceded(
            tok(alt((literal("MAX-ACCESS"), literal("ACCESS")))),
            access_specifier,
        ),
        macro_status,
        macro_description,
        macro_reference,
        opt(alt((index, augments))),
        opt(macro_defval),
        sym("::="),
        oid_expr,
    )
        .map(|t| {
            ModuleDecl::ObjectType(
                t.0.to_string(),
                t.11,
                t.2,
                ObjectTypeDetails {
                    unit_of_measure: t.3.map(|s| s.to_string()),
                    indexing: t.8,
                },
            )
        })
        .parse_next(input)
}

/// Parse a `NOTIFICATION-TYPE` macro.
pub(crate) fn notification_type(input: &mut &str) -> PResult<ModuleDecl> {
    let objects = separated(1.., identifier, sym(","));
    (
        identifier,
        kw("NOTIFICATION-TYPE"),
        opt(preceded(
            kw("OBJECTS"),
            delimited(sym("{"), objects, sym("}")),
        )),
        macro_status,
        macro_description,
        macro_reference,
        sym("::="),
        oid_expr,
    )
        .map(|t| {
            ModuleDecl::NotificationType(
                t.0.to_string(),
                t.7,
                t.2.unwrap_or(vec![])
                    .into_iter()
                    .map(|s| s.to_string())
                    .collect(),
            )
        })
        .parse_next(input)
}

/// Parse a `MODULE-COMPLIANCE` macro.
pub(crate) fn module_compliance(input: &mut &str) -> PResult<ModuleDecl> {
    let mandatory_groups = preceded(
        kw("MANDATORY-GROUPS"),
        delimited(sym("{"), separated(1.., identifier, sym(",")), sym("}")),
    )
    .map(|v: Vec<&str>| v);
    let compliance_group = preceded(kw("GROUP"), terminated(identifier, macro_description));
    let compliance_object = preceded(
        kw("OBJECT"),
        terminated(
            identifier,
            (
                opt(preceded(kw("SYNTAX"), asn_type)),
                opt(preceded(kw("WRITE-SYNTAX"), asn_type)),
                opt(preceded(kw("MIN-ACCESS"), access_specifier)),
                macro_description,
            ),
        ),
    );
    let compliances = repeat(1.., alt((compliance_group, compliance_object))).map(|v: Vec<&str>| v);
    let modules = repeat(
        0..,
        (
            preceded(
                kw("MODULE"),
                opt((
                    not(alt((
                        literal("MANDATORY-GROUPS"),
                        literal("OBJECT"),
                        literal("GROUP"),
                    ))),
                    identifier,
                )),
            ),
            opt(mandatory_groups),
            opt(compliances),
        ),
    )
    .map(|v: Vec<_>| v);

    (
        identifier,
        kw("MODULE-COMPLIANCE"),
        macro_status,
        macro_description,
        macro_reference,
        modules,
        sym("::="),
        oid_expr,
    )
        .map(|t| ModuleDecl::ModuleCompliance(t.0.to_string(), t.7))
        .parse_next(input)
}

/// Parse an `OBJECT-GROUP` macro.
pub(crate) fn object_group(input: &mut &str) -> PResult<ModuleDecl> {
    let objects = preceded(
        kw("OBJECTS"),
        delimited(sym("{"), separated(1.., identifier, sym(",")), sym("}")),
    )
    .map(|v: Vec<&str>| v);
    (
        identifier,
        kw("OBJECT-GROUP"),
        objects,
        macro_status,
        macro_description,
        macro_reference,
        sym("::="),
        oid_expr,
    )
        .map(|t| {
            ModuleDecl::ObjectGroup(
                t.0.to_string(),
                t.7,
                t.2.into_iter().map(|s| s.to_string()).collect(),
            )
        })
        .parse_next(input)
}

/// Parse a `NOTIFICATION-GROUP` macro.
pub(crate) fn notification_group(input: &mut &str) -> PResult<ModuleDecl> {
    let notifications = preceded(
        kw("NOTIFICATIONS"),
        delimited(sym("{"), separated(1.., identifier, sym(",")), sym("}")),
    )
    .map(|v: Vec<&str>| v);
    (
        identifier,
        kw("NOTIFICATION-GROUP"),
        notifications,
        macro_status,
        macro_description,
        macro_reference,
        sym("::="),
        oid_expr,
    )
        .map(|t| {
            ModuleDecl::NotificationGroup(
                t.0.to_string(),
                t.7,
                t.2.into_iter().map(|s| s.to_string()).collect(),
            )
        })
        .parse_next(input)
}

/// Parse a macro definition.
///
/// The name is returned but the body is thrown away, as the grammars for SMI macros are all
/// hard-coded in this parser.
pub(crate) fn macro_def(input: &mut &str) -> PResult<ModuleDecl> {
    (
        identifier,
        kw("MACRO"),
        sym("::="),
        kw("BEGIN"),
        repeat_till(0.., tok(till_line_ending), kw("END")).map(|t: ((), &str)| t),
    )
        .map(|t| ModuleDecl::MacroDef(t.0.to_string()))
        .parse_next(input)
}

/// Parse an `AGENT-CAPABILITIES` macro.
pub(crate) fn agent_capabilities(input: &mut &str) -> PResult<ModuleDecl> {
    let identifier_list = || separated(1.., identifier, sym(",")).map(|v: Vec<&str>| v);
    let variation = (
        preceded(kw("VARIATION"), identifier),
        opt(preceded(kw("SYNTAX"), asn_type)),
        opt(preceded(kw("WRITE-SYNTAX"), asn_type)),
        opt(preceded(kw("ACCESS"), access_specifier)),
        opt(preceded(
            kw("CREATION-REQUIRES"),
            delimited(sym("{"), identifier_list(), sym("}")),
        )),
        opt(macro_defval),
        macro_description,
    );
    let module = (
        preceded(kw("SUPPORTS"), identifier),
        preceded(
            kw("INCLUDES"),
            delimited(sym("{"), identifier_list(), sym("}")),
        ),
        repeat(0.., variation).map(|v: Vec<_>| v),
    );
    (
        identifier,
        kw("AGENT-CAPABILITIES"),
        preceded(kw("PRODUCT-RELEASE"), quoted_string),
        macro_status,
        macro_description,
        macro_reference,
        repeat(0.., module).map(|v: Vec<_>| v),
        sym("::="),
        oid_expr,
    )
        .map(|t| ModuleDecl::AgentCapabilities(t.0.to_string(), t.8))
        .parse_next(input)
}

/// Parse a `TRAP-TYPE` macro.
pub(crate) fn trap_type(input: &mut &str) -> PResult<ModuleDecl> {
    let identifier_list = || separated(1.., identifier, sym(",")).map(|v: Vec<&str>| v);
    (
        identifier,
        kw("TRAP-TYPE"),
        preceded(kw("ENTERPRISE"), identifier),
        preceded(
            kw("VARIABLES"),
            delimited(sym("{"), identifier_list(), sym("}")),
        ),
        macro_description,
        macro_reference,
        sym("::="),
        unsigned::<u32>,
    )
        .map(|_| ModuleDecl::Irrelevant)
        .parse_next(input)
}

#[cfg(test)]
mod tests {
    use super::*;
    //use crate::parser::{ModuleDecl, ObjectTypeDetails, RawOidExpr, TableIndexing};

    macro_rules! parse_ok {
        ($parser:expr, $case:literal, $val:expr) => {{
            let mut input = $case;
            let result = ($parser)(&mut input).expect("parse failed");
            assert_eq!(result, $val);
            assert_eq!(input, "");
        }};
    }

    #[test]
    fn oid_expression() {
        parse_ok!(
            oid_expr,
            "{ bonk 0 1 }",
            RawOidExpr {
                parent: "bonk".to_string(),
                fragment: vec![0, 1].into()
            }
        );

        parse_ok!(
            oid_expr,
            "{ 424 0 1 }",
            RawOidExpr {
                parent: "".to_string(),
                fragment: vec![424, 0, 1].into()
            }
        );

        parse_ok!(
            oid_expr,
            "{ iso foo(42) bar(7) 6 }",
            RawOidExpr {
                parent: "iso".to_string(),
                fragment: vec![42, 7, 6].into()
            }
        );
    }
}
