/**
 * Default symbol for a Lab chart from the symbols the user's sources serve
 * (docs/ROADMAP.md → 80.5).
 *
 * Prefer EURUSD, then the first forex symbol, then the first crypto symbol.
 * Anything else (an arbitrary venue listing such as 0001.HK) is never picked
 * as a default. Null lets the caller keep its current symbol instead.
 */

interface DefaultSymbolCandidate {
  name: string;
  category?: string | null;
  assetClass?: string | null;
  market?: string | null;
}

function code(name: string): string {
  return name.trim().toUpperCase().replace(/[^A-Z0-9]/g, "");
}

function rawClass(symbol: DefaultSymbolCandidate): string {
  return (symbol.category ?? symbol.assetClass ?? "").trim().toUpperCase();
}

function isForex(symbol: DefaultSymbolCandidate): boolean {
  const raw = rawClass(symbol);
  if (["FOREX", "FX", "CURRENCIES", "CURRENCY"].includes(raw)) return true;
  return (symbol.market ?? "").trim().toLowerCase() === "fx";
}

function isCrypto(symbol: DefaultSymbolCandidate): boolean {
  return ["CRYPTO", "CRYPTOCURRENCIES"].includes(rawClass(symbol));
}

export function preferredLabSymbol<T extends DefaultSymbolCandidate>(
  symbols: readonly T[],
): T | null {
  if (symbols.length === 0) return null;
  const eur = symbols.find((symbol) => code(symbol.name) === "EURUSD");
  if (eur) return eur;
  const forex = symbols.find(isForex);
  if (forex) return forex;
  const crypto = symbols.find(isCrypto);
  if (crypto) return crypto;
  return null;
}

export function defaultLabSymbol(symbols: readonly DefaultSymbolCandidate[]): string | null {
  return preferredLabSymbol(symbols)?.name ?? null;
}
