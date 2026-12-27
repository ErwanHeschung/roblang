use rob_lexer::{tokenize, LexErrorKind, StrPart, Token};
use rob_span::Span;

/// Tokens of a valid source.
fn lex(source: &str) -> Vec<Token> {
    let lexed = tokenize(source);
    assert_eq!(lexed.errors, vec![], "in {source:?}");
    lexed.tokens.into_iter().map(|t| t.token).collect()
}

/// Errors of an invalid source, with the text they point to.
fn errors(source: &str) -> Vec<(LexErrorKind, &str)> {
    let errors = tokenize(source).errors.into_iter();
    errors
        .map(|e| (e.kind, &source[e.span.start..e.span.end]))
        .collect()
}

fn ident(name: &str) -> Token {
    Token::Ident(name.to_owned())
}

#[test]
fn integers() {
    assert_eq!(lex("1_000 0xFF_EC"), [Token::Int(1000), Token::Int(0xFFEC)]);
    assert_eq!(lex("0o755 0b1010_0001"), [Token::Int(493), Token::Int(161)]);
    assert_eq!(lex("18446744073709551615"), [Token::Int(u64::MAX)]);
    assert_eq!(
        lex("0x1e+3"),
        [Token::Int(0x1e), Token::Plus, Token::Int(3)]
    );
}

#[test]
fn floats() {
    assert_eq!(
        lex("3.25 6.022e23"),
        [Token::Float(3.25), Token::Float(6.022e23)]
    );
    assert_eq!(lex("1e5 1E-5"), [Token::Float(1e5), Token::Float(1e-5)]);
    assert_eq!(
        lex("2.5e+3 1_0.2_5"),
        [Token::Float(2500.0), Token::Float(10.25)]
    );
}

#[test]
fn numbers_next_to_dots() {
    assert_eq!(lex("0..10"), [Token::Int(0), Token::DotDot, Token::Int(10)]);
    assert_eq!(
        lex("1.5..2.5"),
        [Token::Float(1.5), Token::DotDot, Token::Float(2.5)]
    );
    assert_eq!(
        lex("65.toChar"),
        [Token::Int(65), Token::Dot, ident("toChar")]
    );
    assert_eq!(
        lex("e.0.1"),
        [
            ident("e"),
            Token::Dot,
            Token::Int(0),
            Token::Dot,
            Token::Int(1)
        ]
    );
}

#[test]
fn invalid_numbers() {
    use LexErrorKind::*;
    for source in [
        "12abc", "0x", "0x_1", "0b102", "1.5f", "1e", "1.5e", "1e_5", "1._5", "2e+3x",
    ] {
        let found = errors(source);
        if source == "1._5" {
            // `1` `.` `_5`: valid tokens, rejected later as an unknown member.
            assert_eq!(found, []);
        } else {
            assert_eq!(found, [(InvalidNumber, source)]);
        }
    }
    for source in ["18446744073709551616", "1e999"] {
        assert_eq!(errors(source), [(NumberTooLarge, source)]);
    }
}

#[test]
fn characters() {
    assert_eq!(lex(r"'a' '\n'"), [Token::Char('a'), Token::Char('\n')]);
    assert_eq!(lex(r"'\'' 'é'"), [Token::Char('\''), Token::Char('é')]);
    assert_eq!(lex(r"'\u{1F600}'"), [Token::Char('😀')]);
}

#[test]
fn invalid_characters() {
    use LexErrorKind::*;
    assert_eq!(errors("'' ;"), [(InvalidCharLiteral, "''")]);
    assert_eq!(errors("'ab' ;"), [(InvalidCharLiteral, "'ab'")]);
    assert_eq!(errors("'a;\nx"), [(InvalidCharLiteral, "'a")]);
    assert_eq!(errors(r"'\q'"), [(InvalidEscape, r"\q")]);
    assert_eq!(errors(r"'\u{D800}'"), [(InvalidEscape, r"\u{D800}")]);
}

#[test]
fn string_escapes() {
    let text = "a\tb \"q\" $x \u{e9}".to_owned();
    assert_eq!(
        lex(r#""a\tb \"q\" \$x \u{E9}""#),
        [Token::Str(vec![StrPart::Text(text)])]
    );
    assert_eq!(lex(r#""""#), [Token::Str(vec![])]);
}

#[test]
fn comment_markers_in_strings_are_text() {
    let text = "https://a /* b".to_owned();
    assert_eq!(
        lex(r#""https://a /* b""#),
        [Token::Str(vec![StrPart::Text(text)])]
    );
}

#[test]
fn interpolation_keeps_source_positions() {
    let source = r#""é ${name}: ${m["k}"] + f({ 1 })}!""#;
    let lexed = tokenize(source);
    assert_eq!(lexed.errors, []);
    let Token::Str(parts) = &lexed.tokens[0].token else {
        panic!("expected a string");
    };
    let mut found = Vec::new();
    for part in parts {
        match part {
            StrPart::Text(text) => found.push(format!("text {text}")),
            StrPart::Interpolation { tokens, span } => {
                found.push(format!("part {}", &source[span.start..span.end]));
                for t in tokens {
                    found.push(source[t.span.start..t.span.end].to_owned());
                }
            }
        }
    }
    assert_eq!(
        found,
        [
            "text é ",
            "part ${name}",
            "name",
            "text : ",
            "part ${m[\"k}\"] + f({ 1 })}",
            "m",
            "[",
            "\"k}\"",
            "]",
            "+",
            "f",
            "(",
            "{",
            "1",
            "}",
            ")",
            "text !",
        ]
    );
}

#[test]
fn invalid_strings() {
    use LexErrorKind::*;
    assert_eq!(errors(r#""costs $5" x"#), [(LoneDollar, "$")]);
    assert_eq!(
        errors(r#""\q \u{} ok""#),
        [(InvalidEscape, r"\q"), (InvalidEscape, r"\u{}")]
    );
    assert_eq!(errors("x = \"abc;\ny"), [(UnterminatedString, "\"")]);
    assert_eq!(errors("\"abc\\"), [(UnterminatedString, "\"")]);
    assert_eq!(errors("\"a ${b"), [(UnterminatedInterpolation, "${")]);
    // The quote meant to close the string opens a nested one: report only the cause.
    assert_eq!(errors("\"a ${b\";"), [(UnterminatedInterpolation, "${")]);
    assert_eq!(errors("\"a ${b /* c"), [(UnterminatedInterpolation, "${")]);
}

#[test]
fn deep_nesting_does_not_overflow_the_stack() {
    // Only the cause is reported.
    let found = tokenize(&"\"${".repeat(50_000)).errors;
    let kinds: Vec<_> = found.iter().map(|error| error.kind).collect();
    assert_eq!(kinds, [LexErrorKind::InterpolationTooDeep]);
}

#[test]
fn comments() {
    assert_eq!(lex("a // b\nc"), [ident("a"), ident("c")]);
    assert_eq!(lex("a /* b /* c */ d */ e"), [ident("a"), ident("e")]);
    assert_eq!(lex("a /**/ /= b"), [ident("a"), Token::SlashEq, ident("b")]);
    assert_eq!(
        errors("a /* b /* c */"),
        [(LexErrorKind::UnterminatedComment, "/*")]
    );
}

#[test]
fn operators_take_the_longest_match() {
    use Token::*;
    assert_eq!(
        lex("-> - >= > ?: ?. ? !! != ! .. . && || == ="),
        [
            Arrow,
            Minus,
            GreaterEq,
            Greater,
            Elvis,
            QuestionDot,
            Question,
            BangBang,
            NotEq,
            Bang,
            DotDot,
            Dot,
            AndAnd,
            OrOr,
            EqEq,
            Eq
        ]
    );
    // Nested generics must close one level at a time.
    assert_eq!(lex(">>"), [Greater, Greater]);
    assert_eq!(
        lex("& | ^ ~ << &= |= ^= <<= && ||"),
        [Amp, Pipe, Caret, Tilde, Shl, AmpEq, PipeEq, CaretEq, ShlEq, AndAnd, OrOr]
    );
}

#[test]
fn keywords_are_whole_words() {
    assert_eq!(
        lex("mut mutable _ _x"),
        [Token::Mut, ident("mutable"), Token::Underscore, ident("_x")]
    );
}

#[test]
fn unexpected_characters_do_not_stop_the_lexer() {
    let lexed = tokenize("a @# b € \\c");
    assert_eq!(lexed.tokens.len(), 3);
    assert_eq!(lexed.tokens[2].span, Span::new(12, 13));
    let kind = LexErrorKind::UnexpectedCharacter;
    assert_eq!(
        errors("a @# b € \\c"),
        [(kind, "@#"), (kind, "€"), (kind, "\\")]
    );
}
