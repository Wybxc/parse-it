From Coq Require Import Lists.List Arith.PeanoNat.
Import ListNotations.

(* The Rust frontend tracks a flat shape and packs it at capture boundaries. *)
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

(* Value and recognition interpretations of a total, pure fragment.
   Effects in Rust that influence recognition have no erasure rule here. *)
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

Theorem capture_erasure {A} (p : Parser A) input :
  recognize (erase p) input = recognize p input.
Proof. unfold recognize, erase, bind, empty; destruct (p input) as [[v rest]|]; reflexivity. Qed.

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

(* An entry can hold either an observed success or an observed failure.
   Validity covers the complete observation selected by the mode. *)
Definition memoized {A} (p : Parser A) (table : Input -> option (option (A * Input))) :=
  fun input => match table input with Some observed => observed | None => p input end.

Theorem memo_transparency {A} (p : Parser A) table :
  (forall input observed, table input = Some observed -> p input = observed) ->
  forall input, memoized p table input = p input.
Proof.
  intros Valid input. unfold memoized.
  destruct (table input) as [cached|] eqn:Cached; [symmetry; now apply Valid|reflexivity].
Qed.

(* Endpoint candidates are in ascending source order. The result at each
   endpoint is already the first declaration accepting there. *)
Fixpoint longest {Rule} (candidates : list (option Rule)) : option Rule :=
  match candidates with
  | [] => None
  | candidate :: rest =>
      match longest rest with Some rule => Some rule | None => candidate end
  end.

Lemma longest_append {Rule} (prefix suffix : list (option Rule)) :
  longest (prefix ++ suffix) =
  match longest suffix with Some rule => Some rule | None => longest prefix end.
Proof.
  induction prefix as [|head rest IH]; simpl.
  - destruct (longest suffix); reflexivity.
  - rewrite IH. destruct (longest suffix); reflexivity.
Qed.

Theorem skip_failed_continuation {Rule} (prefix tail : list (option Rule)) :
  longest tail = None -> longest (prefix ++ tail) = longest prefix.
Proof. intros Failed; now rewrite longest_append, Failed. Qed.

(* A one-parameter typed template. Its rule argument has an associated
   result type A. Instantiation returns a parser at the same result type. *)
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
