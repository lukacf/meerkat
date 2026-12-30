/-
Reuse of checked-action evaluations across predecessors.

A cached program returns a residual computation (including all frame copies)
rather than the representative's post-state. The residual is always executed
on the actual predecessor. Disabled inputs and either stage's errors are
observable. The source extractor supplies the set of early reads per label.
-/
namespace Predecessors

variable {Field Value Label Error : Type}
abbrev State (Field Value : Type) := Field → Value

/-- A conditional tree of writes to a single entry. Guards and payloads
have already been supplied by the query. The original map is arbitrary. -/
inductive Cell (V : Type) where
  | put (v : V)
  | drop
  | keep
  | branch (condition : Bool) (yes no : Cell V)

inductive Edit (V : Type) where
  | put (v : V)
  | drop
  | keep

variable {M K V : Type}

def Cell.compile : Cell V → Edit V
  | .put v => .put v
  | .drop => .drop
  | .keep => .keep
  | .branch b left right => if b then left.compile else right.compile

/-- The two interpretations use exactly the same unmodified map helpers. -/
def Cell.direct (set : M → K → V → M) (remove : M → K → M)
    (old : M) (key : K) : Cell V → M
  | .put v => set old key v
  | .drop => remove old key
  | .keep => old
  | .branch b left right => if b then left.direct set remove old key
                              else right.direct set remove old key

def Edit.apply (set : M → K → V → M) (remove : M → K → M)
    (old : M) (key : K) : Edit V → M
  | .put v => set old key v
  | .drop => remove old key
  | .keep => old

theorem Cell.compile_correct (set : M → K → V → M) (remove : M → K → M)
    (old : M) (key : K) (expression : Cell V) :
    expression.compile.apply set remove old key = expression.direct set remove old key := by
  induction expression with
  | put | drop | keep => rfl
  | branch b left right ihLeft ihRight =>
    cases b
    · exact ihRight
    · exact ihLeft

#print axioms Cell.compile_correct

inductive Result (S E : Type) where
  | disabled
  | failed (reason : E)
  | enabled (next : S) (ambiguous : Bool)

/-- Only inputs observed before forming an edit can affect the cache entry.
Branches may short circuit. A residual may still fail during application. -/
inductive Query (Field Value A : Type) (reads : Field → Prop) where
  | done (answer : A)
  | ask (key : Field) (allowed : reads key)
      (branch : Value → Query Field Value A reads)

variable {A : Type} {reads : Field → Prop}

def Query.eval (s : State Field Value) : Query Field Value A reads → A
  | .done a => a
  | .ask key _ branch => (branch (s key)).eval s

theorem Query.independent (q : Query Field Value A reads)
    {s t : State Field Value} (same : ∀ key, reads key → s key = t key) :
    q.eval s = q.eval t := by
  induction q with
  | done => rfl
  | ask key allowed branch ih =>
    change (branch (s key)).eval s = (branch (t key)).eval t
    rw [same key allowed]
    exact ih (t key)

abbrev Step (S L E : Type) := S → L → Result S E

structure Plan (F V L E : Type) where
  reads : L → F → Prop
  query (l : L) : Query F V (State F V → Result (State F V) E) (reads l)
  representative : L → State F V → State F V
  same (l : L) (s : State F V) (key : F) :
    reads l key → representative l s key = s key

variable (plan : Plan Field Value Label Error)

def Plan.direct : Step (State Field Value) Label Error :=
  fun s l => (plan.query l).eval s s

def Plan.cached : Step (State Field Value) Label Error :=
  fun s l => (plan.query l).eval (plan.representative l s) s

theorem Plan.label (s : State Field Value) (l : Label) :
    plan.cached s l = plan.direct s l :=
  congrArg (fun residual => residual s)
    ((plan.query l).independent (plan.same l s))

variable {S L E : Type}

/-- No quotienting of successive frontiers. A filter can inspect every
original field, including the step counter and the complete map domains. -/
def Frontier (init keep : S → Prop) (step : Step S L E) : Nat → S → Prop
  | 0 => init
  | n + 1 => fun t => keep t ∧ ∃ s l a, Frontier init keep step n s ∧
      step s l = .enabled t a

/-- This is the complete labelled observation relation, before filtering
destinations. In particular no outgoing boundary outcome is dropped. -/
def Observed (init keep : S → Prop) (step : Step S L E)
    (n : Nat) (s : S) (l : L) (r : Result S E) : Prop :=
  Frontier init keep step n s ∧ step s l = r

variable (init keep : State Field Value → Prop)

theorem Plan.frontier (n : Nat) (s : State Field Value) :
    Frontier init keep plan.cached n s ↔ Frontier init keep plan.direct n s := by
  induction n generalizing s with
  | zero => exact Iff.rfl
  | succ n ih =>
    constructor
    · rintro ⟨k, src, l, a, old, step⟩
      exact ⟨k, src, l, a, (ih src).mp old, (plan.label src l).symm.trans step⟩
    · rintro ⟨k, src, l, a, old, step⟩
      exact ⟨k, src, l, a, (ih src).mpr old, (plan.label src l).trans step⟩

theorem Plan.observed (n : Nat) (s : State Field Value) (l : Label)
    (r : Result (State Field Value) Error) :
    Observed init keep plan.cached n s l r ↔ Observed init keep plan.direct n s l r :=
  ⟨fun h => ⟨(plan.frontier init keep n s).mp h.1, (plan.label s l).symm.trans h.2⟩,
   fun h => ⟨(plan.frontier init keep n s).mpr h.1, (plan.label s l).trans h.2⟩⟩

def safe (invariant : S → Prop) : Result S E → Prop
  | .disabled => True
  | .failed _ => False
  | .enabled s ambiguous => invariant s ∧ ambiguous = false

def Checks (init keep : S → Prop) (step : Step S L E) (inv : S → Prop) : Prop :=
  (∀ s, init s → inv s) ∧ (∀ n s l r, Observed init keep step n s l r → safe inv r)

theorem Plan.checks (invariant : State Field Value → Prop) :
    Checks init keep plan.cached invariant ↔ Checks init keep plan.direct invariant :=
  ⟨fun h => ⟨h.1, fun n s l r o => h.2 n s l r ((plan.observed init keep n s l r).mpr o)⟩,
   fun h => ⟨h.1, fun n s l r o => h.2 n s l r ((plan.observed init keep n s l r).mp o)⟩⟩

#print axioms Plan.observed
#print axioms Plan.checks

end Predecessors
