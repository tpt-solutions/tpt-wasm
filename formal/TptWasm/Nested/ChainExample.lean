import TptWasm.Proofs.Chain

/-!
# The composed passes on a concrete nested program

The program is an `if` with empty arms and a constant return, with no locals:

```text
if (i32.const 1) then () else ()
return i32.const 3
```

Its lowering has no value on any edge, so the threading precondition (an empty, parameterless
edge) holds, and block 5, whose only instruction is a branch with no arguments, can be threaded.
Block 5 also merges into block 4, which has no other predecessor. The composed theorems in
`TptWasm.Proofs.Chain` apply to it.
-/

namespace TptWasm
namespace Nested
namespace ChainExample

open V4Straight MachineDiamond IfControl V4Diamond

/-- The program body. -/
def body0 : List Stmt := [.ifElse [.i32Const 1] [.straight []] [.straight []]]

/-- The return expression. -/
def ret0 : List Instr := [.i32Const 3]

/-- The function: its body is the flat layout of the program. -/
def fn0 : FunctionState :=
  { params := [], results := [.i32], localTypes := [], body := flatSeq body0 ++ ret0 }

/-- The store holds the function as index 0. -/
def store0 : Store := { functions := [fn0] }

/-- The start configuration: one frame, no locals. -/
def c0 : Configuration :=
  { store := store0, frames := [⟨0, [], 0, 0, 0, 0⟩], operandStack := [], controlStack := [] }

/-- The IR state the lowering starts from. -/
def s0 : IR.State := { values := fun _ => .i32 0, store := store0 }

/-- The configuration after the body: the condition is consumed and nothing else changes. -/
def c1 : Configuration := c0

/-- The configuration after the return expression: the stack holds `i32 3`. -/
def c2 : Configuration := { c0 with operandStack := [.i32 3] }

/-- The lowered program, as Lean reduces `lowerProg` on it. -/
def lf0 : IR.Function :=
  { params := [], locals := [], declared := [],
    blocks :=
      [{ id := 0, params := [], instrs := [], terminator := .branch 3 [] },
        { id := 1, params := [], instrs := [.constI32 0 3], terminator := .ret [0] },
        { id := 3, params := [], instrs := [.constI32 1 1],
          terminator := .condBranch 1 (5, []) (7, []) },
        { id := 5, params := [], instrs := [], terminator := .branch 4 [] },
        { id := 4, params := [], instrs := [], terminator := .branch 2 [] },
        { id := 7, params := [], instrs := [], terminator := .branch 6 [] },
        { id := 6, params := [], instrs := [], terminator := .branch 2 [] },
        { id := 2, params := [], instrs := [], terminator := .branch 1 [] }],
    entry := 0 }

theorem lowering0 : lowerProg body0 ret0 0 = some lf0 := by with_unfolding_all rfl

theorem sup0 : SupSeqL body0 := by simp [body0, SupSeqL, SupStmtL, V4Diamond.Supported]

theorem supR0 : ∀ i ∈ ret0, V4Diamond.Supported i := by simp [ret0, V4Diamond.Supported]

theorem bc0 : BoundCorr c0 s0 (List.range' 0 0) := by
  refine ⟨rfl, rfl, ⟨⟨0, [], 0, 0, 0, 0⟩, rfl, rfl⟩, ?_⟩
  intro id hid
  simp at hid

theorem globals0 : V4Diamond.GlobalsI32 c0.store := by
  intro g hg
  simp [c0, store0] at hg

theorem h1 : runSeq 0 body0 c0 = some (c1, []) := by
  simp only [runSeq, runStmt, body0, c0, c1]
  rfl

theorem h2 : runWasm ret0 c1 = some (c2, []) := rfl

/-- Block 5 branches with no arguments to block 4, which branches with none to block 2: the chain
from 4 to 2 has one empty block, so block 5 can be threaded straight to block 2. -/
theorem chain0 : IR.Chain lf0.blocks 4 2 1 :=
  IR.Chain.link (c := { id := 4, params := [], instrs := [], terminator := .branch 2 [] })
    (by decide) rfl rfl rfl (IR.Chain.done 2)

theorem from0 : ∀ b ∈ lf0.blocks, b.id = 5 → b.terminator = .branch 4 [] := by
  intro b hb hid
  simp [lf0] at hb
  rcases hb with rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl <;> simp_all

/-- The threaded program returns `3`, the same as the Wasm run. -/
theorem thread_example :
    ∃ n, IR.runFunction (IR.threadEdge lf0 5 2) n s0 = .returned [] [.i32 3] :=
  nested_threaded_chain 0 body0 ret0 0 lf0 lowering0 c0 c1 c2 [] [] s0 bc0 globals0 sup0 supR0
    h1 h2 5 4 2 1 from0 chain0

/-- Block 4 has one predecessor, block 5, which branches to it with no arguments: 5 merges into 4. -/
def b5 : IR.Block := { id := 5, params := [], instrs := [], terminator := .branch 4 [] }
def b4 : IR.Block := { id := 4, params := [], instrs := [], terminator := .branch 2 [] }

theorem merge0 : IR.MergeCtx lf0 5 4 b5 b4 [] := by
  constructor <;> first | decide | simp [lf0, b5, b4] | intro X hX h; simp_all [lf0]

/-- The merge of 5 into 4 returns `3`, the same as the Wasm run. -/
theorem merge_example :
    ∃ n, IR.runFunction (IR.mergeFn lf0 5 4 b4 []) n s0 = .returned [] [.i32 3] :=
  nested_merged_chain 0 body0 ret0 0 lf0 lowering0 c0 c1 c2 [] [] s0 bc0 globals0 sup0 supR0
    h1 h2 5 4 b5 b4 [] merge0

/-- Block 7 has one predecessor, so it merges into block 6 once block 5 has been threaded past
block 4: threading then merging on the same program. -/
def b7 : IR.Block := { id := 7, params := [], instrs := [], terminator := .branch 6 [] }
def b6 : IR.Block := { id := 6, params := [], instrs := [], terminator := .branch 2 [] }

theorem merge1 : IR.MergeCtx (IR.threadEdge lf0 5 2) 7 6 b7 b6 [] := by
  constructor <;> first | decide | simp [lf0, b7, b6, IR.threadEdge, IR.retarget] | intro X hX h; simp_all [lf0]

theorem thread_then_merge_example :
    ∃ n, IR.runFunction (IR.mergeFn (IR.threadEdge lf0 5 2) 7 6 b6 []) n s0
      = .returned [] [.i32 3] :=
  nested_thread_then_merge 0 body0 ret0 0 lf0 lowering0 c0 c1 c2 [] [] s0 bc0 globals0 sup0 supR0
    h1 h2 5 4 2 1 from0 chain0 7 6 b7 b6 [] merge1

/-- The constant the lowering's condition reads: value 1, the `i32.const 1` in block 3. -/
def k0 : IR.ValueId → Option (IR.BlockId × Int) :=
  fun c => if c = 1 then some (3, 1) else none

/-- Block 3: the `i32.const 1` and the condition branch it feeds. -/
def b3 : IR.Block :=
  { id := 3, params := [], instrs := [.constI32 1 1], terminator := .condBranch 1 (5, []) (7, []) }

theorem fold0 : IR.FoldCtx lf0 k0 := by
  have hk : ∀ c D k, k0 c = some (D, k) → c = 1 ∧ D = 3 ∧ k = 1 := by
    intro c D k h
    by_cases hc : c = 1
    · simp only [k0, hc, ↓reduceIte, Option.some.injEq, Prod.mk.injEq] at h
      exact ⟨hc, h.1.symm, h.2.symm⟩
    · simp [k0, hc] at h
  constructor
  · decide
  · intro c D k h
    obtain ⟨rfl, rfl, rfl⟩ := hk c D k h
    exact ⟨b3, by simp [lf0, b3], rfl, by simp [b3]⟩
  · intro B hB i hi c D k h hc
    obtain ⟨rfl, rfl, rfl⟩ := hk c D k h
    simp [lf0] at hB
    rcases hB with rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl <;>
      simp_all [IR.definedBy]
  · intro B hB c D k h
    obtain ⟨rfl, rfl, rfl⟩ := hk c D k h
    simp [lf0] at hB
    rcases hB with rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl <;> simp
  · intro X hX c D k h hr
    obtain ⟨rfl, rfl, rfl⟩ := hk c D k h
    simp [lf0] at hX
    rcases hX with rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl <;>
      first
      | (left; rfl)
      | (exfalso; simp [IR.Terminator.reads] at hr)

/-- Folding the constant condition returns `3`, the same as the Wasm run. -/
theorem fold_example :
    ∃ n, IR.runFunction (IR.foldFnConsts lf0 k0) n s0 = .returned [] [.i32 3] :=
  nested_folded_chain 0 body0 ret0 0 lf0 lowering0 c0 c1 c2 [] [] s0 bc0 globals0 sup0 supR0
    h1 h2 k0 fold0

/-- Folding leaves a branch alone, so the folded terminators of the unconditional blocks are
unchanged. -/
theorem foldTerm_branch (a : IR.BlockId) (args : List IR.ValueId) :
    IR.foldTermConsts k0 (.branch a args) = .branch a args := rfl

theorem foldTerm_ret (vs : List IR.ValueId) : IR.foldTermConsts k0 (.ret vs) = .ret vs := rfl

/-- The folded program: block 3's condition is now a branch to block 5, and the rest is unchanged. -/
theorem from_fold0 : ∀ b ∈ (IR.foldFnConsts lf0 k0).blocks, b.id = 5 →
    b.terminator = .branch 4 [] := by
  intro b hb hid
  simp [IR.foldFnConsts, lf0, IR.foldBlockConsts, foldTerm_branch, foldTerm_ret] at hb
  rcases hb with rfl | rfl | rfl | rfl | rfl | rfl | rfl | rfl <;> simp_all

theorem chain_fold0 : IR.Chain (IR.foldFnConsts lf0 k0).blocks 4 2 1 :=
  IR.Chain.link (c := { id := 4, params := [], instrs := [], terminator := .branch 2 [] })
    (by simp [IR.foldFnConsts, lf0, IR.foldBlockConsts, foldTerm_branch, foldTerm_ret, IR.findBlock]) rfl rfl rfl (IR.Chain.done 2)

theorem merge_fold0 : IR.MergeCtx (IR.threadEdge (IR.foldFnConsts lf0 k0) 5 2) 7 6 b7 b6 [] := by
  constructor <;> first | decide | simp [IR.foldFnConsts, IR.threadEdge, IR.retarget, lf0, b7, b6, IR.foldBlockConsts, foldTerm_branch, foldTerm_ret] | intro X hX h; simp_all [IR.foldFnConsts, lf0, foldTerm_branch, foldTerm_ret]

/-- Folding, then threading, then merging: the three passes on the nested program still return `3`. -/
theorem fold_thread_merge_example :
    ∃ n, IR.runFunction (IR.mergeFn (IR.threadEdge (IR.foldFnConsts lf0 k0) 5 2) 7 6 b6 []) n s0
      = .returned [] [.i32 3] :=
  nested_fold_thread_merge 0 body0 ret0 0 lf0 lowering0 c0 c1 c2 [] [] s0 bc0 globals0 sup0 supR0
    h1 h2 k0 fold0 5 4 2 1 from_fold0 chain_fold0 7 6 b7 b6 [] merge_fold0

end ChainExample
end Nested
end TptWasm
