/**
 * Journal trade detail drawer (docs/ROADMAP.md → 42.11).
 *
 * One drawer per row: fills, the note editor (autosave + undo), tag chips,
 * setup, rating, star, the attachment gallery, and MAE/MFE with the context
 * the server derived. Every write goes to the journal API; this component keeps
 * no state the server cannot rebuild from `GET /journal/trades/:id`.
 */

import { useEffect, useMemo, useRef, useState } from "react";
import { X } from "lucide-react";
import { cn } from "../../lib/utils.ts";
import { ocdBaseUrl } from "../../ocd/alerts.ts";
import {
  journalApi,
  type JournalAttachment,
  type JournalDetail,
  type JournalTag,
} from "../../ocd/journal.ts";

function price(value: number | null | undefined): string {
  if (value == null) return "—";
  const digits = Math.abs(value) >= 100 ? 2 : Math.abs(value) >= 10 ? 3 : 5;
  return value.toFixed(digits);
}

function money(value: number | null | undefined): string {
  if (value == null) return "—";
  return `${value < 0 ? "−" : ""}$${Math.abs(value).toFixed(2)}`;
}

function day(seconds: number): string {
  return new Date(seconds * 1000).toISOString().slice(0, 16).replace("T", " ");
}

export interface TradeDetailDrawerProps {
  tradeId: string | null;
  onClose: () => void;
  baseUrl?: string;
  /** Autosave delay; tests shorten it. */
  noteDebounceMs?: number;
  /** Defaults to `window.confirm`; tests pass a stub. */
  confirm?: (message: string) => boolean;
}

export function TradeDetailDrawer({
  tradeId,
  onClose,
  baseUrl = ocdBaseUrl(),
  noteDebounceMs = 800,
  confirm = (message) => window.confirm(message),
}: TradeDetailDrawerProps) {
  const [detail, setDetail] = useState<JournalDetail | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [note, setNote] = useState("");
  const [savedNote, setSavedNote] = useState("");
  const [undoNote, setUndoNote] = useState("");
  const [tagDraft, setTagDraft] = useState("");
  const [allTags, setAllTags] = useState<JournalTag[]>([]);
  const [setup, setSetup] = useState("");
  const [lightbox, setLightbox] = useState<JournalAttachment | null>(null);
  const [uploading, setUploading] = useState(false);
  const [loadedTradeId, setLoadedTradeId] = useState<string | null>(null);
  // The paste handler may fire twice for one gesture in some browsers.
  const lastPaste = useRef(Number.NEGATIVE_INFINITY);
  const activeTrade = useRef(tradeId);
  const loadSeq = useRef(0);
  const patchSeq = useRef(0);
  const uploadSeq = useRef(0);
  const pendingNote = useRef<{
    tradeId: string;
    note: string;
    savedNote: string;
    baseUrl: string;
  } | null>(null);

  useEffect(() => {
    activeTrade.current = tradeId;
  }, [tradeId]);

  const applyDetail = (next: JournalDetail): void => {
    const newest = next.notes[next.notes.length - 1];
    setDetail(next);
    setNote(newest?.bodyMd ?? "");
    setSavedNote(newest?.bodyMd ?? "");
    setUndoNote("");
    setSetup(next.setup ?? "");
  };

  const load = async (id: string): Promise<void> => {
    const seq = ++loadSeq.current;
    const next = await journalApi.detail(id, baseUrl);
    if (seq !== loadSeq.current || activeTrade.current !== id) return;
    applyDetail(next);
  };

  // Resetting the drawer synchronously on a trade switch is intentional: the
  // old trade must disappear in the same render as the new loading state.
  /* eslint-disable react-hooks/set-state-in-effect */
  useEffect(() => {
    loadSeq.current += 1;
    patchSeq.current += 1;
    uploadSeq.current += 1;
    if (!tradeId) {
      setDetail(null);
      setLoadedTradeId(null);
      setLoading(false);
      setError(null);
      setUploading(false);
      return;
    }
    let cancelled = false;
    setDetail(null);
    setLoadedTradeId(null);
    setLoading(true);
    setError(null);
    setUploading(false);
    setNote("");
    setSavedNote("");
    setUndoNote("");
    setSetup("");
    setTagDraft("");
    setLightbox(null);
    journalApi
      .detail(tradeId, baseUrl)
      .then((next) => {
        if (cancelled) return;
        applyDetail(next);
        setLoadedTradeId(tradeId);
      })
      .catch((problem: unknown) => {
        if (cancelled) return;
        setError(problem instanceof Error ? problem.message : "trade unavailable");
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    journalApi
      .tags(baseUrl)
      .then((tags) => {
        if (!cancelled) setAllTags(tags);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [tradeId, baseUrl]);
  /* eslint-enable react-hooks/set-state-in-effect */

  // Autosave: one note row per settled edit, debounced so a burst is one save.
  useEffect(() => {
    if (!tradeId || loadedTradeId !== tradeId || note === savedNote) return;
    const pending = { tradeId, note, savedNote, baseUrl };
    pendingNote.current = pending;
    const timer = window.setTimeout(() => {
      if (pendingNote.current === pending) pendingNote.current = null;
      void journalApi
        .addNote(pending.tradeId, pending.note, pending.baseUrl)
        .then((created) => {
          if (activeTrade.current !== pending.tradeId) return;
          setUndoNote(pending.savedNote);
          setSavedNote(pending.note);
          setDetail((current) =>
            current && current.id === pending.tradeId
              ? { ...current, notes: [...current.notes, created] }
              : current,
          );
        })
        .catch((problem: unknown) => {
          if (activeTrade.current !== pending.tradeId) return;
          setError(problem instanceof Error ? problem.message : "note not saved");
        });
    }, noteDebounceMs);
    return () => window.clearTimeout(timer);
  }, [note, savedNote, tradeId, baseUrl, noteDebounceMs, loadedTradeId]);

  // A pending debounce belongs to the trade that was open: flush it on switch
  // or unmount rather than dropping the typed note.
  useEffect(() => {
    return () => {
      const pending = pendingNote.current;
      pendingNote.current = null;
      if (!pending) return;
      void journalApi
        .addNote(pending.tradeId, pending.note, pending.baseUrl)
        .catch(() => {});
    };
  }, [tradeId, baseUrl]);

  const patch = (body: Parameters<typeof journalApi.patch>[1]): void => {
    const id = tradeId;
    if (!id) return;
    const seq = ++patchSeq.current;
    void journalApi
      .patch(id, body, baseUrl)
      .then((next) => {
        if (seq !== patchSeq.current || activeTrade.current !== id) return;
        setDetail(next);
      })
      .catch((problem: unknown) => {
        if (seq !== patchSeq.current || activeTrade.current !== id) return;
        setError(problem instanceof Error ? problem.message : "not saved");
      });
  };

  const upload = async (files: FileList | File[] | null): Promise<void> => {
    const id = tradeId;
    if (!id || !files) return;
    const images = [...files].filter((file) => file.type.startsWith("image/"));
    if (images.length === 0) return;
    const seq = ++uploadSeq.current;
    setUploading(true);
    try {
      for (const file of images) {
        await journalApi.uploadAttachment(id, file, baseUrl);
      }
      if (activeTrade.current === id) await load(id);
    } catch (problem) {
      if (seq === uploadSeq.current && activeTrade.current === id) {
        setError(problem instanceof Error ? problem.message : "upload failed");
      }
    } finally {
      if (seq === uploadSeq.current && activeTrade.current === id) setUploading(false);
    }
  };

  const tagNames = useMemo(() => detail?.tags.map((tag) => tag.name) ?? [], [detail]);
  const setTags = (names: string[]): void => patch({ tags: names });

  const addTag = (): void => {
    const name = tagDraft.trim();
    if (!name || tagNames.includes(name)) {
      setTagDraft("");
      return;
    }
    setTags([...tagNames, name]);
    setTagDraft("");
  };

  const togglePin = (attachment: JournalAttachment): void => {
    const id = tradeId;
    if (!id) return;
    void journalApi
      .patchAttachment(attachment.id, { pinned: !attachment.pinned }, baseUrl)
      .then(() => (activeTrade.current === id ? load(id) : undefined))
      .catch((problem: unknown) => {
        if (activeTrade.current !== id) return;
        setError(problem instanceof Error ? problem.message : "pin not saved");
      });
  };

  const removeAttachment = (attachment: JournalAttachment): void => {
    const id = tradeId;
    if (!id) return;
    if (!confirm("Delete this screenshot?")) return;
    void journalApi
      .deleteAttachment(attachment.id, baseUrl)
      .then(() => (activeTrade.current === id ? load(id) : undefined))
      .catch((problem: unknown) => {
        if (activeTrade.current !== id) return;
        setError(problem instanceof Error ? problem.message : "delete failed");
      });
  };

  if (!tradeId) return null;

  return (
    <div className="fixed inset-y-0 right-0 z-50 flex w-[440px] max-w-[96vw] flex-col border-l border-outline bg-card shadow-2xl">
      <div className="flex items-center justify-between border-b border-outline px-3 py-2">
        <div>
          <h2 className="text-sm font-semibold text-foreground">
            {detail ? `${detail.symbol} ${detail.side}` : "Trade"}
          </h2>
          {detail && (
            <p className="text-[10px] text-muted-foreground">
              {detail.entryTimeUnknown ? "entry time unknown" : day(detail.openedAt)} ·{" "}
              {detail.status} · {detail.source}
            </p>
          )}
        </div>
        <button onClick={onClose} aria-label="Close trade details" className="text-muted-foreground hover:text-foreground">
          <X className="icon-md" />
        </button>
      </div>

      <div
        className="min-h-0 flex-1 overflow-y-auto px-3 py-2"
        onPaste={(event) => {
          if (event.timeStamp - lastPaste.current < 100) return;
          lastPaste.current = event.timeStamp;
          void upload(event.clipboardData?.files ?? null);
        }}
        onDragOver={(event) => event.preventDefault()}
        onDrop={(event) => {
          event.preventDefault();
          void upload(event.dataTransfer?.files ?? null);
        }}
      >
        {loading && <p className="text-xs text-muted-foreground">Loading trade…</p>}
        {error && (
          <p role="alert" className="mb-2 text-xs text-destructive">
            {error}
          </p>
        )}
        {detail && (
          <div className="space-y-3">
            <div className="grid grid-cols-3 gap-x-3 gap-y-1 text-[11px]">
              <span className="text-muted-foreground">Lots</span>
              <span className="col-span-2 tabular-nums">{detail.lotsTotal.toFixed(2)}</span>
              <span className="text-muted-foreground">Entry</span>
              <span className="col-span-2 tabular-nums">{price(detail.entryAvg)}</span>
              <span className="text-muted-foreground">Exit</span>
              <span className="col-span-2 tabular-nums">{price(detail.exitAvg)}</span>
              <span className="text-muted-foreground">Net</span>
              <span className={cn("col-span-2 tabular-nums", detail.net >= 0 ? "text-emerald-500" : "text-red-500")}>
                {money(detail.net)}
              </span>
              <span className="text-muted-foreground">R</span>
              <span className="col-span-2 tabular-nums">
                {detail.rMultiple == null ? "—" : detail.rMultiple.toFixed(2)}
              </span>
              <span className="text-muted-foreground">MAE / MFE</span>
              <span className="col-span-2 tabular-nums">
                {price(detail.mae)} / {price(detail.mfe)}
              </span>
              <span className="text-muted-foreground">Context</span>
              <span className="col-span-2">
                {detail.session ?? "—"} · weekday {detail.weekday ?? "—"}
                {detail.pendingContext ? " · pending" : ""}
              </span>
            </div>

            <div>
              <h3 className="mb-1 text-[11px] font-medium text-foreground">Fills</h3>
              <table className="w-full text-[10px]">
                <thead className="text-muted-foreground">
                  <tr className="text-left">
                    <th className="py-0.5 pr-2 font-medium">Time</th>
                    <th className="py-0.5 pr-2 font-medium">Kind</th>
                    <th className="py-0.5 pr-2 font-medium">Side</th>
                    <th className="py-0.5 pr-2 text-right font-medium">Price</th>
                    <th className="py-0.5 text-right font-medium">Lots</th>
                  </tr>
                </thead>
                <tbody>
                  {detail.fills.map((fill, index) => (
                    <tr key={index} className="border-t border-outline">
                      <td className="py-0.5 pr-2 tabular-nums">{day(fill.ts)}</td>
                      <td className="py-0.5 pr-2">{fill.kind}</td>
                      <td className="py-0.5 pr-2">{fill.side}</td>
                      <td className="py-0.5 pr-2 text-right tabular-nums">{price(fill.price)}</td>
                      <td className="py-0.5 text-right tabular-nums">{fill.lots.toFixed(2)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>

            <div>
              <div className="mb-1 flex items-center justify-between">
                <h3 className="text-[11px] font-medium text-foreground">Notes</h3>
                <button
                  type="button"
                  onClick={() => setNote(undoNote)}
                  disabled={!undoNote}
                  className="text-[10px] text-muted-foreground hover:text-foreground disabled:opacity-40"
                >
                  Undo
                </button>
              </div>
              <textarea
                aria-label="Note"
                value={note}
                onChange={(event) => setNote(event.target.value)}
                rows={6}
                className="w-full rounded-control border border-outline bg-transparent px-2 py-1 font-mono text-[11px] text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-primary"
              />
              <p className="text-[10px] text-muted-foreground">Autosaved · markdown</p>
            </div>

            <div>
              <h3 className="mb-1 text-[11px] font-medium text-foreground">Tags</h3>
              <div className="flex flex-wrap items-center gap-1">
                {detail.tags.map((tag) => (
                  <span
                    key={tag.id}
                    className="flex items-center gap-1 rounded-control bg-secondary px-1.5 py-0.5 text-[10px]"
                    style={tag.color ? { color: tag.color } : undefined}
                  >
                    {tag.name}
                    <button
                      type="button"
                      aria-label={`Remove tag ${tag.name}`}
                      onClick={() => setTags(tagNames.filter((name) => name !== tag.name))}
                      className="text-muted-foreground hover:text-foreground"
                    >
                      ×
                    </button>
                  </span>
                ))}
                <input
                  aria-label="Add tag"
                  list="journal-tag-options"
                  value={tagDraft}
                  placeholder="tag"
                  onChange={(event) => setTagDraft(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key === "Enter") {
                      event.preventDefault();
                      addTag();
                    }
                  }}
                  className="w-20 rounded-control border border-outline bg-transparent px-1 py-0.5 text-[10px] text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-primary"
                />
                <datalist id="journal-tag-options">
                  {allTags.map((tag) => (
                    <option key={tag.id} value={tag.name} />
                  ))}
                </datalist>
              </div>
            </div>

            <div className="flex items-center gap-2">
              <label className="text-[11px] text-muted-foreground" htmlFor="journal-setup">
                Setup
              </label>
              <input
                id="journal-setup"
                value={setup}
                onChange={(event) => setSetup(event.target.value)}
                onBlur={() => patch({ setup })}
                onKeyDown={(event) => {
                  if (event.key === "Enter") patch({ setup });
                }}
                className="w-32 rounded-control border border-outline bg-transparent px-1.5 py-0.5 text-[11px] text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-primary"
              />
              <div className="ml-auto flex items-center gap-1" aria-label="Rating">
                {[1, 2, 3, 4, 5].map((value) => (
                  <button
                    key={value}
                    type="button"
                    aria-label={`Rate ${value}`}
                    aria-pressed={(detail.rating ?? 0) >= value}
                    onClick={() => patch({ rating: detail.rating === value ? 0 : value })}
                    className={cn(
                      "text-xs",
                      (detail.rating ?? 0) >= value ? "text-amber-500" : "text-muted-foreground/40",
                    )}
                  >
                    ★
                  </button>
                ))}
                <button
                  type="button"
                  aria-label={detail.starred ? "Unstar trade" : "Star trade"}
                  onClick={() => patch({ starred: !detail.starred })}
                  className={cn("ml-1 text-xs", detail.starred ? "text-amber-500" : "text-muted-foreground")}
                >
                  {detail.starred ? "★ saved" : "☆ star"}
                </button>
              </div>
            </div>

            <div>
              <h3 className="mb-1 text-[11px] font-medium text-foreground">Screenshots</h3>
              <p className="mb-1 text-[10px] text-muted-foreground">
                Paste an image or drop a file here.
              </p>
              {uploading && <p className="text-[10px] text-muted-foreground">Uploading…</p>}
              <div className="grid grid-cols-3 gap-1">
                {detail.attachments.map((attachment) => (
                  <div key={attachment.id} className="group relative">
                    <button
                      type="button"
                      onClick={() => setLightbox(attachment)}
                      className="block w-full overflow-hidden rounded-control border border-outline"
                    >
                      <img
                        src={`${baseUrl}${attachment.url}`}
                        alt={attachment.tf ? `${attachment.tf} ${attachment.kind}` : attachment.kind}
                        className="h-20 w-full object-cover"
                      />
                    </button>
                    <div className="absolute right-0 top-0 flex gap-1 bg-black/60 p-0.5 opacity-0 group-hover:opacity-100">
                      <button
                        type="button"
                        aria-label={`${attachment.pinned ? "Unpin" : "Pin"} screenshot`}
                        onClick={() => togglePin(attachment)}
                        className="text-[10px] text-white"
                      >
                        {attachment.pinned ? "unpin" : "pin"}
                      </button>
                      <button
                        type="button"
                        aria-label="Delete screenshot"
                        onClick={() => removeAttachment(attachment)}
                        className="text-[10px] text-white"
                      >
                        del
                      </button>
                    </div>
                  </div>
                ))}
              </div>
            </div>
          </div>
        )}
      </div>

      {lightbox && (
        <div
          role="dialog"
          aria-label="Screenshot"
          className="fixed inset-0 z-[60] flex items-center justify-center bg-black/80 p-4"
          onClick={() => setLightbox(null)}
        >
          <img
            src={`${baseUrl}${lightbox.url}`}
            alt={lightbox.tf ? `${lightbox.tf} capture` : "capture"}
            className="max-h-full max-w-full rounded-control border border-outline"
          />
        </div>
      )}
    </div>
  );
}
