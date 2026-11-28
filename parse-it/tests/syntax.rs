use parse_it::{parse_it, GreenNode, ParseIt, SyntaxElement, SyntaxToken, SyntaxTokenKind};

parse_it! {
    #[lexer]
    mod lexer {
        pub Tokens -> () {
            r"\s+|//[^\n]*" => continue,
            r"\p{Alphabetic}+" => (),
            r"[();!?]" => (),
        }
    }

    #[parser]
    mod grammar {
        type Lexer = super::lexer::Tokens;

        pub Program -> () { 'f' '(' Item Expect<')'> ';' => (), }
        pub Speculation -> () {
            Lost '!' => (),
            Item ';' => (),
        }
        pub Probe -> () { &(Item ';' Item) Item => (), }

        Item -> () { ['x' | 'y' | 'é'] => (), }
        Lost -> () { Item => (), }
    }
}

fn leaves<'a>(
    node: &'a GreenNode,
    tokens: &mut Vec<&'a SyntaxToken>,
    rules: &mut Vec<&'static str>,
    errors: &mut usize,
) {
    rules.push(node.kind());
    for child in node.children() {
        match child {
            SyntaxElement::Node(node) => leaves(node, tokens, rules, errors),
            SyntaxElement::Token(token) => tokens.push(token),
            SyntaxElement::Error(_) => *errors += 1,
        }
    }
}

#[test]
fn tree_preserves_unicode_trivia_original_text_and_virtual_repairs() {
    let source = "  // call\n f(é;  ";
    let tree = grammar::Program::default().parse_syntax(source);
    assert!(tree.is_complete());
    assert_eq!(tree.diagnostics().len(), 1);
    let mut tokens = Vec::new();
    let mut rules = Vec::new();
    let mut errors = 0;
    leaves(tree.root(), &mut tokens, &mut rules, &mut errors);
    assert_eq!(rules, ["<source>", "Program", "Item"]);
    assert_eq!(errors, 1);
    assert_eq!(
        tokens
            .iter()
            .map(|token| &source[token.span.start..token.span.end])
            .collect::<String>(),
        source
    );
    assert!(tokens
        .iter()
        .any(|token| token.kind == SyntaxTokenKind::Trivia));
    assert_eq!(
        tokens
            .iter()
            .filter(|token| matches!(token.kind, SyntaxTokenKind::Inserted(_)))
            .count(),
        1
    );
    assert_eq!(tree.dependency().consumed.end.get(), 4);
    assert_eq!(tree.dependency().inspected.end.get(), 5);
}

#[test]
fn speculative_nodes_rollback_but_inspected_event_dependencies_remain() {
    let tree = grammar::Speculation::default().parse_syntax("é ;");
    assert!(tree.is_complete());
    assert!(tree.diagnostics().is_empty());
    let mut tokens = Vec::new();
    let mut rules = Vec::new();
    let mut errors = 0;
    leaves(tree.root(), &mut tokens, &mut rules, &mut errors);
    assert_eq!(rules, ["<source>", "Speculation", "Item"]);
    assert_eq!(
        tokens
            .iter()
            .filter(|token| token.kind == SyntaxTokenKind::Matched)
            .count(),
        2
    );

    let source = "x;y?";
    let tree = grammar::Probe::default().parse_syntax(source);
    assert!(!tree.is_complete());
    assert_eq!(tree.dependency().consumed.end.get(), 1);
    assert_eq!(tree.dependency().inspected.end.get(), 3);
    tokens.clear();
    rules.clear();
    leaves(tree.root(), &mut tokens, &mut rules, &mut errors);
    assert_eq!(errors, 1);
    assert_eq!(
        tokens
            .iter()
            .map(|token| &source[token.span.start..token.span.end])
            .collect::<String>(),
        source
    );
    assert_eq!(tokens.last().unwrap().kind, SyntaxTokenKind::Unparsed);
}
