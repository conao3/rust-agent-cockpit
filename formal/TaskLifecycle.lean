/-!
Specification of the task lifecycle transition rule implemented by
`is_valid_transition` in `src-tauri/src/monitoring/state.rs`.

Running this file prints the complete transition table. The Rust tests check
both transition paths against that table.
-/

namespace TaskLifecycle

inductive State where
  | sent
  | ack
  | inProgress
  | done
  | failed
  deriving DecidableEq, Repr

namespace State

def rank : State → Nat
  | sent => 0
  | ack => 1
  | inProgress => 2
  | done => 3
  | failed => 3

def terminal : State → Bool
  | done => true
  | failed => true
  | _ => false

def name : State → String
  | sent => "sent"
  | ack => "ack"
  | inProgress => "in_progress"
  | done => "done"
  | failed => "failed"

def all : List State := [sent, ack, inProgress, done, failed]

theorem mem_all (s : State) : s ∈ all := by
  cases s <;> decide +kernel

end State

def accepts : Option State → State → Bool
  | none, _ => true
  | some a, b => !a.terminal && (a == b || decide (a.rank < b.rank))

def step (a b : State) : State :=
  if accepts (some a) b then b else a

theorem forall_of_all {p : State → Prop} (h : ∀ s ∈ State.all, p s) (s : State) : p s :=
  h s (State.mem_all s)

theorem first_state_is_free (b : State) : accepts none b = true := rfl

theorem terminal_is_final : ∀ a b : State, a.terminal = true → accepts (some a) b = false := by
  have h : ∀ a ∈ State.all, ∀ b ∈ State.all,
      a.terminal = true → accepts (some a) b = false := by decide +kernel
  exact fun a b => h a (State.mem_all a) b (State.mem_all b)

theorem never_moves_backward : ∀ a b : State, a.rank ≤ (step a b).rank := by
  have h : ∀ a ∈ State.all, ∀ b ∈ State.all, a.rank ≤ (step a b).rank := by decide +kernel
  exact fun a b => h a (State.mem_all a) b (State.mem_all b)

theorem forward_skips_are_accepted :
    ∀ a b : State, a.rank < b.rank → accepts (some a) b = true := by
  have h : ∀ a ∈ State.all, ∀ b ∈ State.all,
      a.rank < b.rank → accepts (some a) b = true := by decide +kernel
  exact fun a b => h a (State.mem_all a) b (State.mem_all b)

theorem heartbeat_is_accepted_until_terminal :
    ∀ a : State, accepts (some a) a = !a.terminal :=
  forall_of_all (by decide +kernel)

theorem rejected_event_keeps_state :
    ∀ a b : State, accepts (some a) b = false → step a b = a := by
  intro a b h
  simp [step, h]

/-- No sequence of events moves a finished task. -/
theorem finished_task_is_stable (a : State) (h : a.terminal = true) (events : List State) :
    events.foldl step a = a := by
  induction events with
  | nil => rfl
  | cons b rest ih =>
    rw [List.foldl_cons, rejected_event_keeps_state a b (terminal_is_final a b h)]
    exact ih

def table : String :=
  let row (a : Option State) (b : State) : String :=
    let source := (a.map State.name).getD "none"
    let decision := if accepts a b then "accept" else "reject"
    s!"{source}\t{b.name}\t{decision}\n"
  String.join <|
    (none :: State.all.map some).flatMap fun a => State.all.map (row a)

end TaskLifecycle

def main : IO Unit :=
  IO.print TaskLifecycle.table
