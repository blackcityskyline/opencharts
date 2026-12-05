# Pipeline — owner, planner, agent

Three roles, one source of truth: `docs/ROADMAP.md`.

| Role | Who | Writes |
|---|---|---|
| Owner | the repository owner | decisions, in the planning chat |
| Planner | Claude, in the planning chat | `docs/BACKEND.md`, roadmap steps, reviews |
| Agent | the coding agent running the autonomous loop | code, tests, ticks, commits |

## Loop

1. **Owner → planner.** The owner describes what he wants in plain words. The
   planner asks until the behaviour is unambiguous, then writes it as roadmap
   steps: one commit each, the files involved, the test that must fail without
   the change, and the commit message. Design changes go into BACKEND.md first.
2. **Planner → repo.** Steps land on a `plan/*` branch. The owner merges it;
   merging is the go signal.
3. **Agent.** Takes the first unchecked step, implements it, runs the gate,
   ticks the box, commits with the given message, repeats. When a step is
   unclear or contradicts BACKEND.md it writes `> blocked: <reason>` under the
   step and stops instead of guessing.
4. **Review.** The owner tells the planner "review". The planner reads the
   commits since the last review against their steps, and answers with either
   ✓ or fix-up steps (`17.3a`, `17.3b`) inserted right after the step they fix,
   on a new `plan/*` branch. The planner does not rewrite the agent's code;
   the agent fixes its own work so the loop stays one-directional.
5. **Blocked.** A `> blocked:` note comes back to the planning chat; the
   planner resolves it with the owner and edits the step.

## Rules for steps

- Behaviour is stated as observable outcomes, not implementation wishes.
- Every algorithm that exists in both TypeScript and Rust is pinned by a JSON
  fixture in `server/fixtures/` that both test suites read.
- No step deploys. No step touches secrets. No step raises the bundle budget
  without saying why.
- A step bigger than one reviewable commit is split before the agent sees it.
