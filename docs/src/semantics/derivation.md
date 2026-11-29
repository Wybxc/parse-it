# Demand and selected derivations

An array length read from the source must be available before parsing the
array. Its element values may only be needed to construct the final
output. Under `defer_actions = true` a rule can compute the length when
recognition needs it and retain plans for elements until the chosen
derivation is evaluated.

```rust
use parse_it::{parse_it, ParseIt};

parse_it! {
    #[parser]
    #[parse_it(defer_actions = true)]
    mod grammar {
        type Lexer = parse_it::CharLexer;

        pub Array -> Vec<char> {
            size:Length ':' values:Values(size) => values,
        }
        Length -> usize { '1' => 1, '2' => 2, }
        Values(size: usize) -> Vec<char> { @'x'{size} => self, }
    }
}

let parser = grammar::Array::default();
assert_eq!(parser.parse("2:xx").unwrap(), ['x', 'x']);
assert!(parser.check("2:x").is_err());
```

The compiler resolves each read to the visible capture binding, working
backward through the sequence. Later rule arguments, dynamic bounds,
predicates and actions that can affect recognition all contribute
recognition demand. The final value action contributes output demand.
A name reused later in a production refers to the new binding there.

The sequence and action lowering use these demands in eager, recognition,
discard and deferred execution. Eager parsing can retain immediately
computed values through construction. Recognition evaluates just the
values needed to decide the match. Deferred parsing computes recognition
dependencies as it goes and keeps plans for eligible output-only slots.
A capture needed by both phases uses eager evaluation. Typed terminal
conversions without a reusable plan, fallible actions and mutable
environments also keep their ordinary execution paths.
[Modular Semantic Actions](https://ohmjs.org/pubs/dls2016/modular-semantic-actions.pdf),
[Fast, Flexible, and Declarative Construction of Abstract Syntax Trees with PEGs](https://www.jstage.jst.go.jp/article/ipsjjip/24/1/24_123/_pdf).

In the pure model, applying a total construction changes the output and
leaves the recognized suffix intact.

```coq

Definition construct {A B} (f : A -> B) (p : Parser A) : Parser B :=
  bind p (fun x => empty (f x)).

Theorem deferred_recognition {A B} (f : A -> B) (p : Parser A) input :
  recognize (construct f p) input = recognize p input.
Proof. unfold recognize, construct, bind, empty; destruct (p input) as [[v rest]|]; reflexivity. Qed.

```

Sharing a plan can avoid rediscovering how an expression matched. Its
occurrences retain independent construction obligations. The model
uses a trace of leaf labels as witnesses for those obligations.

```coq

Inductive Plan (A : Type) :=
| leaf : A -> Plan A
| append_plan : Plan A -> Plan A -> Plan A.

Fixpoint occurrences {A} (p : Plan A) : list A :=
  match p with
  | leaf _ label => [label]
  | append_plan _ left_plan right_plan =>
      occurrences left_plan ++ occurrences right_plan
  end.

Theorem shared_occurrences {A} (p : Plan A) :
  occurrences (append_plan A p p) = occurrences p ++ occurrences p.
Proof. reflexivity. Qed.

```

In Rust, two occurrences of the same plan each run their construction
job and can return two owned, non-`Clone` values. Left-recursive seeds
can therefore share recognition work while the action still receives
owned captures. GLL uses sharing to represent multiple derivations of
ambiguous inputs. Parse It uses it for the selected PEG derivation.
[Mutual recursion example](../guide/expressions.md#defer-construction-in-mutually-recursive-rules),
[GLL Parse-Tree Generation](https://pure.royalholloway.ac.uk/ws/files/25269152/GLLsubmit.pdf).
