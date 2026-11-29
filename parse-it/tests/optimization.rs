use parse_it::{parse_it, ParseIt};

macro_rules! grammar {
    ($name:ident, $optimize:literal) => {
        parse_it! {
            #[parser]
            #[parse_it(optimize = $optimize)]
            mod $name {
                type Lexer = parse_it::CharLexer;

                pub Entry -> char {
                    'a' Probe 'x' => 'x',
                    'a' Probe 'y' => 'y',
                    'y' Body => 'y',
                    'é' Body => 'é',
                    '!' ^ 'x' => '!',
                }

                Body -> () {
                    'x' '!' => (),
                    'é' '?' => (),
                    'y' Expect<';'> => (),
                }

                Probe -> () { 'é' 'é' => (), }
            }
        }
    };
}

grammar!(optimized, true);
grammar!(plain, false);

#[test]
fn dispatch_and_memoization_preserve_outputs_control_and_diagnostics() {
    let optimized = optimized::Entry::default();
    let plain = plain::Entry::default();
    fn enumerate(prefix: &mut String, max: usize, compare: &mut impl FnMut(&str)) {
        compare(prefix);
        if max != 0 {
            for token in ['a', 'x', 'y', 'é', '!', '?', ';'] {
                prefix.push(token);
                enumerate(prefix, max - 1, compare);
                prefix.pop();
            }
        }
    }
    enumerate(&mut String::new(), 4, &mut |source| {
        assert_eq!(optimized.parse(source), plain.parse(source), "{source:?}");
        assert_eq!(optimized.check(source), plain.check(source), "{source:?}");
        assert_eq!(
            optimized.parse_prefix(source),
            plain.parse_prefix(source),
            "{source:?}"
        );
        assert_eq!(
            optimized.parse_recovering(source),
            plain.parse_recovering(source),
            "{source:?}"
        );
        let optimized_tree = optimized.parse_syntax(source);
        let plain_tree = plain.parse_syntax(source);
        assert_eq!(
            optimized_tree.is_complete(),
            plain_tree.is_complete(),
            "{source:?}"
        );
        assert_eq!(optimized_tree.root(), plain_tree.root(), "{source:?}");
        assert_eq!(
            optimized_tree.diagnostics(),
            plain_tree.diagnostics(),
            "{source:?}"
        );
    });
}
