# Ordered recognition

A dispatch table can jump straight to a production when two required
literal heads differ. To check that transformation, first choose an
observation. In the pure model a parser returns either a value with its
remaining tokens or ordinary failure. Remaining tokens distinguish matches
that accept the same prefix language but consume different lengths.

Sequence is dependent composition. Ordered choice tries its right operand
at the original input after an ordinary failure. Consequently choice has
an identity and is associative and idempotent in this model. It is
generally noncommutative. Goodman uses semirings to give a single
context-free parser several interpretations. PEG priority gives us a
reason to verify individual laws before adopting that structure.
[Semiring Parsing](https://aclanthology.org/J99-4004/).

```coq
From Coq Require Import Lists.List Arith.PeanoNat.
Import ListNotations.

Definition Input := list nat.
Definition Parser (A : Type) := Input -> option (A * Input).

Definition empty {A} (value : A) : Parser A := fun input => Some (value, input).
Definition failure {A} : Parser A := fun _ => None.

Definition bind {A B} (p : Parser A) (next : A -> Parser B) : Parser B :=
  fun input =>
    match p input with
    | Some (value, rest) => next value rest
    | None => None
    end.

Definition choice {A} (p q : Parser A) : Parser A :=
  fun input => match p input with Some result => Some result | None => q input end.

Definition recognize {A} (p : Parser A) (input : Input) : option Input :=
  option_map snd (p input).

Definition erase {A} (p : Parser A) : Parser unit :=
  bind p (fun _ => empty tt).
```

A successful shared prefix is available to both alternatives, so factoring
it preserves the pure result. Factoring the other end can change the
result. On `ab`, `['a' | ('a' 'b')] end` fails after selecting `'a'`; the
distributed alternatives `[('a' end) | ('a' 'b' end)]` succeed. In the
same model, a token has at most one matching distinct literal head.

```coq
Theorem pure_prefix_distribution {A B} (p : Parser A) (q r : A -> Parser B) input :
  bind p (fun value => choice (q value) (r value)) input =
  choice (bind p q) (bind p r) input.
Proof. unfold bind, choice; destruct (p input) as [[v rest]|]; reflexivity. Qed.

Definition token (wanted : nat) : Parser unit :=
  fun input =>
    match input with
    | [] => None
    | actual :: rest => if Nat.eqb actual wanted then Some (tt, rest) else None
    end.

Definition headed {A} (wanted : nat) (suffix : Parser A) : Parser A :=
  bind (token wanted) (fun _ => suffix).

Definition dispatch {A} (left right : nat) (p q : Parser A) : Parser A :=
  fun input =>
    match input with
    | [] => None
    | actual :: rest =>
        if Nat.eqb actual left then p rest else
        if Nat.eqb actual right then q rest else None
    end.

Theorem distinct_literal_dispatch {A} left right (p q : Parser A) input :
  left <> right ->
  dispatch left right p q input = choice (headed left p) (headed right q) input.
Proof.
  intros Distinct. destruct input as [| actual rest]; [reflexivity|].
  unfold dispatch, choice, headed, bind, token.
  destruct (Nat.eqb actual left) eqn:Left.
  - apply Nat.eqb_eq in Left. subst actual.
    apply Nat.eqb_neq in Distinct. rewrite Distinct.
    destruct (p rest); reflexivity.
  - destruct (Nat.eqb actual right); reflexivity.
Qed.
```

For a pure terminating parser, a positive probe is a test at the current
position. Sequencing two such probes tests their conjunction, so their
order is immaterial in the pure model.

```coq
Definition positive {A} (p : Parser A) : Parser unit :=
  fun input => match p input with
               | Some _ => Some (tt, input)
               | None => None
               end.

Theorem pure_probe_conjunction {A B} (p : Parser A) (q : Parser B) input :
  bind (positive p) (fun _ => positive q) input =
  bind (positive q) (fun _ => positive p) input.
Proof.
  unfold bind, positive.
  destruct (p input) eqn:P; destruct (q input) eqn:Q;
    rewrite ?P, ?Q; reflexivity.
Qed.
```

The generated backend uses the literal-head condition for direct dispatch.
The model gives a law about output and remaining input. The Rust dispatcher
must also preserve diagnostics, cuts and recovery. Differential tests
compare those observations on generated grammars.
[Parsing Expression Grammars](https://pdos.csail.mit.edu/~baford/packrat/popl04/).
