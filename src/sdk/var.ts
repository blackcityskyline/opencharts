/**
 * One script cell that survives bars but not a rollback.
 *
 * The runtime commits every closed bar and rolls the forming bar back before
 * re-running it, so a provisional value can never leak into history
 * (`docs/INDICATOR_SDK.md` → Execution model).
 */
export class Var<T> {
  private committed: T;
  private current: T;

  constructor(initial: T) {
    this.committed = initial;
    this.current = initial;
  }

  get value(): T {
    return this.current;
  }

  set value(value: T) {
    this.current = value;
  }

  /** Make the current value survive the next rollback (called per closed bar). */
  commit(): void {
    this.committed = this.current;
  }

  /** Restore the value the last commit left, discarding the forming-bar run. */
  rollback(): void {
    this.current = this.committed;
  }
}
