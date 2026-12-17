/**
 * Position size from a risk budget (docs/TRADE_TOOL.md → «Формула размера»).
 *
 * `server/fixtures/sizing/cases.json` is read by this module's test and by
 * `server/crates/oc-core/src/sizing.rs`: one set of arithmetic, two languages.
 * The same function exists in Rust because the server sizes orders too.
 *
 * The size always floors to `lotStep`, so the risk actually taken can be lower
 * than the budget but never higher.
 */

export type RiskKind = "percent" | "amount" | "fixedLots";
export type RiskBase = "balance" | "equity";

export interface SizingRisk {
  kind: RiskKind;
  /**
   * Percent of the base, an amount in the account currency, or — for
   * `fixedLots` — the lot size itself, whose real risk is reported back.
   */
  value: number;
  /** Only read for `percent`. */
  base: RiskBase;
}

export interface InstrumentSpec {
  /** Smallest price increment, in price units. */
  tickSize: number;
  /** Money value of one tick for one lot, in the account's currency. */
  tickValue: number;
  lotStep: number;
  minLot: number;
  maxLot: number;
}

export interface SizingInput {
  risk: SizingRisk;
  balance: number;
  equity: number;
  /** Informational: `tickValue` is already in this currency. */
  accountCurrency: string;
  entry: number;
  stop: number;
  /** Optional target, only used to report `rr`. */
  take?: number;
  spec: InstrumentSpec;
  /** Added to the stop distance in ticks when the account pays the spread. */
  spreadTicks?: number;
  /** Round-turn commission per lot, in the account's currency. */
  commissionPerLotRoundTurn?: number;
}

export type SizingErrorCode =
  | "below_min_lot"
  | "zero_distance"
  | "above_max_lot"
  | "invalid_spec";

export interface SizingOk {
  ok: true;
  lots: number;
  /** The budget that was asked for, in the account's currency. */
  riskAmount: number;
  stopTicks: number;
  riskPerLot: number;
  /** `lots x riskPerLot`: the risk the order actually carries. */
  actualRisk: number;
  /** Reward/risk when `take` was given. */
  rr?: number;
}

export interface SizingErr {
  ok: false;
  error: SizingErrorCode;
}

export type SizingResult = SizingOk | SizingErr;

/** Six decimals is plenty for money and keeps the two languages bit-equal. */
function round6(value: number): number {
  return Math.round(value * 1e6) / 1e6;
}

/** Decimal places of a lot step (0.001 → 3), by repeated scaling. */
export function stepDecimals(step: number): number {
  let decimals = 0;
  let scaled = step;
  while (decimals < 8 && Math.abs(Math.round(scaled) - scaled) > 1e-9) {
    scaled *= 10;
    decimals += 1;
  }
  return decimals;
}

export function sizePosition(input: SizingInput): SizingResult {
  const { spec, risk } = input;

  const distance = Math.abs(input.entry - input.stop);
  const ticks = distance / spec.tickSize;
  if (!(distance > 0) || !Number.isFinite(distance) || !(ticks > 0) || !Number.isFinite(ticks)) {
    return { ok: false, error: "zero_distance" };
  }
  const stopTicks = round6(ticks) + (input.spreadTicks ?? 0);

  const riskPerLot =
    stopTicks * spec.tickValue + (input.commissionPerLotRoundTurn ?? 0);
  if (!(riskPerLot > 0) || !Number.isFinite(riskPerLot)) {
    return { ok: false, error: "invalid_spec" };
  }
  if (!(spec.lotStep > 0) || !Number.isFinite(spec.lotStep)) {
    return { ok: false, error: "invalid_spec" };
  }

  const decimals = stepDecimals(spec.lotStep);
  const scale = 10 ** decimals;
  const toStep = (raw: number) => round6(Math.round(raw * scale) / scale);

  let lots: number;
  let riskAmount: number;
  if (risk.kind === "fixedLots") {
    // The trader picked the size; the preview reports what it really risks.
    // An off-grid size is refused rather than silently floored (70.16).
    if (!(risk.value > 0) || !Number.isFinite(risk.value)) {
      return { ok: false, error: "invalid_spec" };
    }
    if (risk.value + 1e-12 < spec.minLot) return { ok: false, error: "below_min_lot" };
    if (risk.value > spec.maxLot + 1e-12) return { ok: false, error: "above_max_lot" };
    const steps = risk.value / spec.lotStep;
    if (Math.abs(steps - Math.round(steps)) > 1e-6) {
      return { ok: false, error: "invalid_spec" };
    }
    lots = toStep(Math.round(steps) * spec.lotStep);
    riskAmount = lots * riskPerLot;
  } else {
    riskAmount =
      risk.kind === "percent"
        ? (risk.value / 100) * (risk.base === "equity" ? input.equity : input.balance)
        : risk.value;
    if (!Number.isFinite(riskAmount)) return { ok: false, error: "invalid_spec" };
    // Floor, not round: the epsilon only undoes binary noise on a whole step.
    const steps = Math.floor(riskAmount / riskPerLot / spec.lotStep + 1e-9);
    lots = toStep(steps * spec.lotStep);
  }

  if (lots + 1e-12 < spec.minLot) return { ok: false, error: "below_min_lot" };
  if (lots > spec.maxLot + 1e-12) return { ok: false, error: "above_max_lot" };

  const result: SizingOk = {
    ok: true,
    lots,
    riskAmount: round6(riskAmount),
    stopTicks: round6(stopTicks),
    riskPerLot: round6(riskPerLot),
    actualRisk: round6(lots * riskPerLot),
  };
  if (input.take != null && Number.isFinite(input.take)) {
    result.rr = round6((input.take - input.entry) / (input.entry - input.stop));
  }
  return result;
}
