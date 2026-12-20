interface UpperLowerData {
  upper: number;
  lower: number;
}
export class UpperLowerInRange<T extends UpperLowerData> {
  private _arr: T[];
  private _chunkSize: number;
  private _cache: Map<string, UpperLowerData | null>;

  constructor(arr: T[], chunkSize = 10) {
    this._arr = arr;
    this._chunkSize = chunkSize;
    this._cache = new Map();
  }

  public getMinMax(startIndex: number, endIndex: number): UpperLowerData | null {
    if (this._arr.length === 0) return null;
    const a = Number.isFinite(startIndex) ? Math.floor(startIndex) : 0;
    const b = Number.isFinite(endIndex) ? Math.floor(endIndex) : this._arr.length - 1;
    const from = Math.max(0, Math.min(a, b));
    const to = Math.min(this._arr.length - 1, Math.max(a, b));
    if (from > to) return null;
    const cacheKey = `${from}:${to}`;
    if (this._cache.has(cacheKey)) {
      return this._cache.get(cacheKey) ?? null;
    }

    const result: UpperLowerData = {
      lower: Infinity,
      upper: -Infinity,
    };
    // Check if we have precalculated min and max values for any of the chunks.
    const startChunkIndex = Math.floor(from / this._chunkSize);
    const endChunkIndex = Math.floor(to / this._chunkSize);
    for (let chunkIndex = startChunkIndex; chunkIndex <= endChunkIndex; chunkIndex++) {
      const chunkStart = chunkIndex * this._chunkSize;
      const chunkEnd = Math.min((chunkIndex + 1) * this._chunkSize - 1, this._arr.length - 1);
      const chunkCacheKey = `${chunkStart}:${chunkEnd}`;

      if (this._cache.has(chunkCacheKey)) {
        const item = this._cache.get(chunkCacheKey);
        if (item) this._check(item, result);
      } else {
        const chunkResult: UpperLowerData = {
          lower: Infinity,
          upper: -Infinity,
        };
        for (let i = chunkStart; i <= chunkEnd; i++) {
          const item = this._arr[i];
          if (item) this._check(item, chunkResult);
        }
        this._cache.set(chunkCacheKey, chunkResult);
        this._check(chunkResult, result);
      }
    }

    this._cache.set(cacheKey, result);
    return result;
  }

  private _check(item: UpperLowerData, state: UpperLowerData) {
    if (!item) return;
    if (item.lower < state.lower) {
      state.lower = item.lower;
    }
    if (item.upper > state.upper) {
      state.upper = item.upper;
    }
  }
}
