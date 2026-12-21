import type * as Config from "../config.ts";

const E = { VITE_HL_BUILDER_ADDRESS: "0x3333333333333333333333333333333333333333", VITE_HL_BUILDER_FEE: "50" };

export function mockWalletConfig(o: typeof Config) {
  return {
    ...o,
    getBuilderAddress: () => o.getBuilderAddress(E),
    getBuilderFeeTenthsBp: () => o.getBuilderFeeTenthsBp(E),
    getBuilderParam: () => o.getBuilderParam(E),
    getMaxFeeRateString: () => o.getMaxFeeRateString(E),
    builderFeeRate: () => o.builderFeeRate(E),
  };
}
