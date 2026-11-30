# Capture shapes and typed arguments

Grouping a sequence should preserve the order in which its captures reach
the action. Record a successful expression's slots as a list of types.
Sequence concatenates lists, and erasure contributes the empty list. Packing
happens at the boundary that materializes a Rust value.

```coq
Definition Shape := list Type.
Definition sequence_shape (left right : Shape) : Shape := left ++ right.
Definition erase_shape (_ : Shape) : Shape := [].

Theorem capture_associative a b c :
  sequence_shape (sequence_shape a b) c = sequence_shape a (sequence_shape b c).
Proof. unfold sequence_shape; now rewrite app_assoc. Qed.

Theorem capture_units a :
  sequence_shape [] a = a /\ sequence_shape a [] = a.
Proof. split; [reflexivity | apply app_nil_r]. Qed.

Theorem erase_shape_idempotent a : erase_shape (erase_shape a) = erase_shape a.
Proof. reflexivity. Qed.
```

The pure erasure operation changes a parser's output to unit and preserves
whether and where it succeeds. Runtime operations with a predicate or
fallible construction still have recognition work after their result is
erased.

```coq
Theorem capture_erasure {A} (p : Parser A) input :
  recognize (erase p) input = recognize p input.
Proof. unfold recognize, erase, bind, empty; destruct (p input) as [[v rest]|]; reflexivity. Qed.
```

A template argument supplies an output type. This small typed template
models one argument, with pairing and erasure. The argument type indexes
the template so substitution preserves the expected result type.

```coq
Inductive Template (A : Type) : Type -> Type :=
| argument : Template A A
| literal : nat -> Template A unit
| pair : forall L R, Template A L -> Template A R -> Template A (L * R)
| silent : forall R, Template A R -> Template A unit.

Fixpoint instantiate {A R} (value : Parser A) (body : Template A R) : Parser R :=
  match body in Template _ output return Parser output with
  | argument _ => value
  | literal _ wanted => token wanted
  | pair _ _ _ lhs rhs =>
      bind (instantiate value lhs) (fun l =>
      bind (instantiate value rhs) (fun r => empty (l, r)))
  | silent _ _ operand => erase (instantiate value operand)
  end.

Theorem typed_argument_instantiation {A} (value : Parser A) input :
  instantiate value (argument A) input = value input.
Proof. reflexivity. Qed.

Theorem silent_instantiation_preserves_recognition {A R}
  (value : Parser A) (operand : Template A R) input :
  recognize (instantiate value (silent A R operand)) input =
  recognize (instantiate value operand) input.
Proof. apply capture_erasure. Qed.
```

The grammar compiler specializes templates before computing effects. A
single capture elaborator assigns each slot a symbolic type and an origin.
Named slots also carry the identity of the Rust pattern that binds them.
Both template projection and generated Rust consume this shape. A captured
rule result is one slot, even if its Rust type is a tuple. A sequence of
independent captures is flattened before it is packed at a value boundary.
Rust checks destructuring, ownership and concrete type equality.

A template substitutes a grammar expression. For an expression with shape
`C`, projection gives `materialize(C)` and substitution contributes `C`
to a surrounding sequence. A type annotation checks `materialize(C)`
without introducing a rule call. A named binding or a user-defined rule
can explicitly pack the whole value into one slot. For example, two
captured characters in an argument followed by a third capture yield a
three-element tuple. Binding that parameter first yields a pair whose
first component is a tuple of two characters.

Names bound inside the expression are local to it. Its Rust code keeps
its source module when specialized into another module. A generated
fragment can provide that lexical scope while matching at the current
cursor and choice boundary. Bare literals contribute no slot until an
explicit capture marker is written in the argument. An erased expression
can retain its own values long enough to supply recognition dependencies.

The Rocq model covers the pure capture laws above. The generated Rust tests
exercise these boundaries directly. [Composition tests](https://github.com/Wybxc/parse-it/blob/parse-it-v0.4.0/parse-it/tests/composition.rs).
