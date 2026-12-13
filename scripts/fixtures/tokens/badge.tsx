// A fixture for `scripts/check-tokens.mjs`: a page that still paints its own
// colours, as the terminal did before 61.1. The gate must catch both.
export function Badge({ up }: { up: boolean }) {
  return <span className={up ? "text-[#0ecb81]" : "text-[#f6465d]"}>{up ? "up" : "down"}</span>;
}
