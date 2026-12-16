/-
Lossless grouping of the three varying RecoverInputLifecycle arguments.

The bridge supplies projections of the pinned guards and symbolic writes.
Lean checks every certificate row and their product. The link from TLA+
to these rows, including independence of the remaining clauses, belongs
to the extractor and TLC. There is no machine implementation here.
-/

namespace Recovery

/- Index inside the declared domain. Using the vector's length proof
directly keeps even the certificate lookup free of extra axioms. -/
private def lookup {α : Type} {n : Nat} (v : Vector α n) (i : Fin n) : α :=
  v.toArray[i.val]'(v.size_toArray.symm ▸ i.isLt)

structure Axis (n : Nat) where
  representative : Vector Nat n
  observation : Vector String n

/- Store raw indices as naturals so that out-of-range literals cannot wrap.
Check closure, idempotence and equality of the actual projections. -/
abbrev Axis.Valid {n : Nat} (a : Axis n) : Prop :=
  ∀ i : Fin n, lookup a.representative i < n ∧
    ∀ j : Fin n, lookup a.representative i = j.val →
      lookup a.representative j = j.val ∧ lookup a.observation j = lookup a.observation i

structure Checked (n : Nat) where
  axis : Axis n
  valid : axis.Valid

variable {n : Nat}

def Checked.choose (a : Checked n) (i : Fin n) : Fin n :=
  ⟨lookup a.axis.representative i, (a.valid i).1⟩

def Checked.observe (a : Checked n) (i : Fin n) : String :=
  lookup a.axis.observation i

theorem Checked.stable (a : Checked n) (i : Fin n) :
    a.choose (a.choose i) = a.choose i ∧ a.observe (a.choose i) = a.observe i :=
  let h := (a.valid i).2 (a.choose i) rfl
  ⟨Fin.ext h.1, h.2⟩

/- Each axis is indexed by precisely its fixed arguments. Shared indices
use the same value on both axes, including the attempt count. -/
structure Tables where
  abandon   : Vector (Vector (Checked 3) 3) 12
  admission : Vector (Vector (Checked 6) 4) 8
  delivery  : Vector (Vector (Vector (Vector (Checked 4) 3) 3) 3) 8

structure Context where
  reason   : Fin 12
  attempts : Fin 3
  phase    : Fin 8
  sequence : Fin 4
  lane     : Fin 3
  run      : Fin 3

structure Block where
  abandon   : Checked 3
  admission : Checked 6
  delivery  : Checked 4

def Tables.block (t : Tables) (x : Context) : Block :=
  ⟨lookup (lookup t.abandon x.reason) x.attempts,
   lookup (lookup t.admission x.phase) x.sequence,
   lookup (lookup (lookup (lookup t.delivery x.phase) x.lane) x.run) x.attempts⟩

/- Fix the predecessor, source arm and all other arguments. Each triple
then identifies one original label, even when several yield the same state. -/
abbrev Label := Fin 3 × Fin 6 × Fin 4
abbrev Projection := String × String × String

def Block.choose (b : Block) (l : Label) : Label :=
  (b.abandon.choose l.1, b.admission.choose l.2.1, b.delivery.choose l.2.2)

def Block.observe (b : Block) (l : Label) : Projection :=
  (b.abandon.observe l.1, b.admission.observe l.2.1, b.delivery.observe l.2.2)

abbrev Class (b : Block) := {r : Label // b.choose r = r}

/-- The set of original labels retained with this representative. -/
def members {b : Block} (c : Class b) (l : Label) : Prop := b.choose l = c.val

theorem Block.stable (b : Block) (l : Label) :
    b.choose (b.choose l) = b.choose l ∧ b.observe (b.choose l) = b.observe l :=
  let a := b.abandon.stable l.1
  let s := b.admission.stable l.2.1
  let d := b.delivery.stable l.2.2
  ⟨Prod.ext a.1 (Prod.ext s.1 d.1), Prod.ext a.2 (Prod.ext s.2 d.2)⟩

inductive Outcome (State Error : Type) where
  | disabled
  | failed (reason : Error)
  | enabled (successor : State) (ambiguous : Bool)

variable {State Error : Type}

/- The remaining guards, writes, frame and checked wrapper can use the
entire predecessor and every fixed argument through this continuation.
The only varying data they receive are the certified projections. -/
abbrev Finish (State Error : Type) := Projection → Outcome State Error

def Expanded (b : Block) (finish : Finish State Error) (l : Label) (o : Outcome State Error) :
    Prop :=
  ∃ c : Class b, members c l ∧ finish (b.observe c.val) = o

structure Lossless (t : Tables) : Prop where
  nonempty (x : Context) (c : Class (t.block x)) : members c c.val
  partition (x : Context) (l : Label) :
    ∃ c : Class (t.block x), members c l ∧ ∀ d : Class (t.block x), members d l → d = c
  reconstruct {S E : Type} (x : Context) (finish : Finish S E) (l : Label) (o : Outcome S E) :
    Expanded (t.block x) finish l o ↔ finish ((t.block x).observe l) = o
  check {S E : Type} (x : Context) (finish : Finish S E) (test : Outcome S E → Prop) :
    (∀ c : Class (t.block x), test (finish ((t.block x).observe c.val))) ↔
    (∀ l : Label, test (finish ((t.block x).observe l)))

theorem Tables.lossless (t : Tables) : Lossless t where
  nonempty _ c := c.property
  partition x l :=
    ⟨⟨(t.block x).choose l, ((t.block x).stable l).1⟩, rfl,
      fun _ h => Subtype.ext h.symm⟩
  reconstruct x finish l o := by
    have h := (t.block x).stable l
    constructor
    · rintro ⟨c, hc, ho⟩
      unfold members at hc
      rw [← hc, h.2] at ho
      exact ho
    · intro ho
      exact ⟨⟨(t.block x).choose l, h.1⟩, rfl, (congrArg finish h.2).trans ho⟩
  check x finish test := by
    constructor
    · intro allClasses l
      have h := (t.block x).stable l
      rw [← h.2]
      exact allClasses ⟨(t.block x).choose l, h.1⟩
    · exact fun allLabels c => allLabels c.val

/-- Include errors and ambiguous transitions in the safety check before
any successor filtering. Label-specific checks can use `reconstruct`. -/
def safe (invariant : State → Prop) : Outcome State Error → Prop
  | .disabled => True
  | .failed _ => False
  | .enabled s ambiguous => invariant s ∧ ambiguous = false

theorem Lossless.safety {t : Tables} (h : Lossless t) (x : Context)
    (finish : Finish State Error) (invariant : State → Prop) :
    (∀ c : Class (t.block x), safe invariant (finish ((t.block x).observe c.val))) ↔
    (∀ l : Label, safe invariant (finish ((t.block x).observe l))) :=
  h.check x finish (safe invariant)

end Recovery
