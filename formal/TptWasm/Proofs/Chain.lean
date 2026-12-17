import TptWasm.Nested.Program
import TptWasm.Proofs.CFG
import TptWasm.Proofs.Threading
import TptWasm.Proofs.MergeBlocks
import TptWasm.Proofs.FoldWhole

/-!
# A composed refinement link: nested Wasm to CFG-pruned IR

The chain `Wasm ≈ IR ≈ Optimized IR` is composed here for the nested subset that
`TptWasm.Nested.Program` lowers. The first link is `nested_ir_run`: the lowered function
returns the Wasm run's events and values. The second is `prune_reachable_sound`: removing the
blocks a run cannot enter (the unreachable-block step of CFG simplification) leaves every
fuel-bounded run unchanged. Composing them gives a statement about the function the Rust pass
actually produces for this program, not about the lowering alone.

Scope: only the unreachable-block step is composed. Empty-block threading, block merging and
constant-condition folding are proved separately (`Proofs/Threading`, `Proofs/MergeBlocks`,
`Proofs/FoldWhole`) and are not yet composed with the nested lowering. The machine link
(`nested_machine`) is not part of this chain.
-/

namespace TptWasm
namespace Nested

open TptWasm.IR V4Straight V4Diamond

open Classical in
/-- The nested program's Wasm run and the IR run of its CFG-pruned lowering agree on events and
returned values. The pruned function keeps exactly the blocks a run from the entry can enter. -/
theorem nested_pruned_chain (k : Nat) (body : List Stmt) (ret : List Instr) (L : Nat)
    (lf : IR.Function)
    (hl : lowerProg body ret L = some lf) (c c1 c2 : Configuration) (e1 e2 : List Event)
    (s : IR.State) (hbc : BoundCorr c s (List.range' 0 L)) (hg : V4Diamond.GlobalsI32 c.store)
    (hsup : SupSeqL body) (hsupR : ∀ i ∈ ret, V4Diamond.Supported i)
    (hrun1 : runSeq k body c = some (c1, e1)) (hrun2 : runWasm ret c1 = some (c2, e2)) :
    ∃ n0, IR.runFunction
        (IR.prune lf (fun id => decide (IR.Reachable lf id))) (n0 + 2) s
      = .returned (e1 ++ e2) c2.operandStack := by
  obtain ⟨n0, h⟩ := nested_ir_run k body ret L lf hl c c1 c2 e1 e2 s hbc hg hsup hsupR hrun1 hrun2
  refine ⟨n0, ?_⟩
  rw [IR.prune_reachable_sound lf (n0 + 2) s]
  exact h


/-- Empty-block threading of the nested lowering: when the lowered function's edges into `from_`
are empty branches that lead through `k` empty blocks to `last`, the threaded function returns the
Wasm run's events and values. -/
theorem nested_threaded_chain (k : Nat) (body : List Stmt) (ret : List Instr) (L : Nat)
    (lf : IR.Function)
    (hl : lowerProg body ret L = some lf) (c c1 c2 : Configuration) (e1 e2 : List Event)
    (s : IR.State) (hbc : BoundCorr c s (List.range' 0 L)) (hg : V4Diamond.GlobalsI32 c.store)
    (hsup : SupSeqL body) (hsupR : ∀ i ∈ ret, V4Diamond.Supported i)
    (hrun1 : runSeq k body c = some (c1, e1)) (hrun2 : runWasm ret c1 = some (c2, e2))
    (from_ t last : IR.BlockId) (kc : Nat)
    (hfrom : ∀ b ∈ lf.blocks, b.id = from_ → b.terminator = .branch t [])
    (hchain : IR.Chain lf.blocks t last kc) :
    ∃ n, IR.runFunction (IR.threadEdge lf from_ last) n s = .returned (e1 ++ e2) c2.operandStack := by
  obtain ⟨n0, h⟩ := nested_ir_run k body ret L lf hl c c1 c2 e1 e2 s hbc hg hsup hsupR hrun1 hrun2
  exact (IR.thread_behaviour lf from_ t last kc hfrom hchain s _ (by simp [IR.NotExhausted])).mp
    ⟨n0 + 2, h⟩

/-- Block merging of the nested lowering: when a merge context holds for the lowered function, the
merged function returns the Wasm run's events and values. -/
theorem nested_merged_chain (k : Nat) (body : List Stmt) (ret : List Instr) (L : Nat)
    (lf : IR.Function)
    (hl : lowerProg body ret L = some lf) (c c1 c2 : Configuration) (e1 e2 : List Event)
    (s : IR.State) (hbc : BoundCorr c s (List.range' 0 L)) (hg : V4Diamond.GlobalsI32 c.store)
    (hsup : SupSeqL body) (hsupR : ∀ i ∈ ret, V4Diamond.Supported i)
    (hrun1 : runSeq k body c = some (c1, e1)) (hrun2 : runWasm ret c1 = some (c2, e2))
    (from_ to : IR.BlockId) (fb tb : IR.Block) (args : List IR.ValueId)
    (C : IR.MergeCtx lf from_ to fb tb args) :
    ∃ n, IR.runFunction (IR.mergeFn lf from_ to tb args) n s
      = .returned (e1 ++ e2) c2.operandStack := by
  obtain ⟨n0, h⟩ := nested_ir_run k body ret L lf hl c c1 c2 e1 e2 s hbc hg hsup hsupR hrun1 hrun2
  exact (IR.merge_behaviour lf from_ to fb tb args C s _ (by simp [IR.NotExhausted])).mp
    ⟨n0 + 2, h⟩

/-- Threading then merging, on the nested lowering: the merge context is stated for the threaded
function, so the second pass's conditions are checked on what the first pass produced. -/
theorem nested_thread_then_merge (k : Nat) (body : List Stmt) (ret : List Instr) (L : Nat)
    (lf : IR.Function)
    (hl : lowerProg body ret L = some lf) (c c1 c2 : Configuration) (e1 e2 : List Event)
    (s : IR.State) (hbc : BoundCorr c s (List.range' 0 L)) (hg : V4Diamond.GlobalsI32 c.store)
    (hsup : SupSeqL body) (hsupR : ∀ i ∈ ret, V4Diamond.Supported i)
    (hrun1 : runSeq k body c = some (c1, e1)) (hrun2 : runWasm ret c1 = some (c2, e2))
    (from_ t last : IR.BlockId) (kc : Nat)
    (hfrom : ∀ b ∈ lf.blocks, b.id = from_ → b.terminator = .branch t [])
    (hchain : IR.Chain lf.blocks t last kc)
    (from2 to : IR.BlockId) (fb tb : IR.Block) (args : List IR.ValueId)
    (C : IR.MergeCtx (IR.threadEdge lf from_ last) from2 to fb tb args) :
    ∃ n, IR.runFunction (IR.mergeFn (IR.threadEdge lf from_ last) from2 to tb args) n s
      = .returned (e1 ++ e2) c2.operandStack := by
  obtain ⟨n1, h1⟩ := nested_threaded_chain k body ret L lf hl c c1 c2 e1 e2 s hbc hg hsup hsupR
    hrun1 hrun2 from_ t last kc hfrom hchain
  exact (IR.merge_behaviour _ from2 to fb tb args C s _ (by simp [IR.NotExhausted])).mp
    ⟨n1, h1⟩

/-- Constant-condition folding of the nested lowering: when the fold context holds for the lowered
function, the folded function returns the Wasm run's events and values. -/
theorem nested_folded_chain (k : Nat) (body : List Stmt) (ret : List Instr) (L : Nat)
    (lf : IR.Function)
    (hl : lowerProg body ret L = some lf) (c c1 c2 : Configuration) (e1 e2 : List Event)
    (s : IR.State) (hbc : BoundCorr c s (List.range' 0 L)) (hg : V4Diamond.GlobalsI32 c.store)
    (hsup : SupSeqL body) (hsupR : ∀ i ∈ ret, V4Diamond.Supported i)
    (hrun1 : runSeq k body c = some (c1, e1)) (hrun2 : runWasm ret c1 = some (c2, e2))
    (consts : IR.ValueId → Option (IR.BlockId × Int)) (C : IR.FoldCtx lf consts) :
    ∃ n, IR.runFunction (IR.foldFnConsts lf consts) n s
      = .returned (e1 ++ e2) c2.operandStack := by
  obtain ⟨n0, h⟩ := nested_ir_run k body ret L lf hl c c1 c2 e1 e2 s hbc hg hsup hsupR hrun1 hrun2
  exact ⟨n0 + 2, by rw [IR.fold_behaviour lf consts C s (n0 + 2)]; exact h⟩

/-- The three passes in the order the optimizer runs them, on the nested lowering: constant-condition
folding, then empty-block threading of the folded function, then block merging of the threaded
function. Each pass's condition is stated for the function it runs on. -/
theorem nested_fold_thread_merge (k : Nat) (body : List Stmt) (ret : List Instr) (L : Nat)
    (lf : IR.Function)
    (hl : lowerProg body ret L = some lf) (c c1 c2 : Configuration) (e1 e2 : List Event)
    (s : IR.State) (hbc : BoundCorr c s (List.range' 0 L)) (hg : V4Diamond.GlobalsI32 c.store)
    (hsup : SupSeqL body) (hsupR : ∀ i ∈ ret, V4Diamond.Supported i)
    (hrun1 : runSeq k body c = some (c1, e1)) (hrun2 : runWasm ret c1 = some (c2, e2))
    (consts : IR.ValueId → Option (IR.BlockId × Int)) (C1 : IR.FoldCtx lf consts)
    (from_ t last : IR.BlockId) (kc : Nat)
    (hfrom : ∀ b ∈ (IR.foldFnConsts lf consts).blocks, b.id = from_ → b.terminator = .branch t [])
    (hchain : IR.Chain (IR.foldFnConsts lf consts).blocks t last kc)
    (from2 to : IR.BlockId) (fb tb : IR.Block) (args : List IR.ValueId)
    (C2 : IR.MergeCtx (IR.threadEdge (IR.foldFnConsts lf consts) from_ last) from2 to fb tb args) :
    ∃ n, IR.runFunction
        (IR.mergeFn (IR.threadEdge (IR.foldFnConsts lf consts) from_ last) from2 to tb args) n s
      = .returned (e1 ++ e2) c2.operandStack := by
  obtain ⟨n0, h⟩ := nested_ir_run k body ret L lf hl c c1 c2 e1 e2 s hbc hg hsup hsupR hrun1 hrun2
  have hfold : IR.runFunction (IR.foldFnConsts lf consts) (n0 + 2) s
      = .returned (e1 ++ e2) c2.operandStack := by
    rw [IR.fold_behaviour lf consts C1 s (n0 + 2)]
    exact h
  have hthr := (IR.thread_behaviour (IR.foldFnConsts lf consts) from_ t last kc hfrom hchain s _
    (by simp [IR.NotExhausted])).mp ⟨n0 + 2, hfold⟩
  exact (IR.merge_behaviour _ from2 to fb tb args C2 s _ (by simp [IR.NotExhausted])).mp hthr

end Nested
end TptWasm
