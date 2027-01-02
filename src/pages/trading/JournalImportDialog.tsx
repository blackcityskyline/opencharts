/**
 * Journal CSV import (docs/ROADMAP.md → 42.13).
 *
 * One dialog: pick a file, the server answers the header, the first rows and
 * the mapping (a saved preset for this file shape, else a guess), the owner
 * corrects the columns, the import reports imported / skipped / failed. The
 * mapping is saved per file shape by the server on every import.
 */

import { useRef, useState } from "react";
import { X } from "lucide-react";
import { ocdBaseUrl } from "../../ocd/alerts.ts";
import {
  journalApi,
  type ImportMapping,
  type ImportPreview,
  type ImportReport,
} from "../../ocd/journal.ts";

const FIELDS: Array<{ key: keyof ImportMapping; label: string; required: boolean }> = [
  { key: "time", label: "Time", required: true },
  { key: "symbol", label: "Symbol", required: true },
  { key: "side", label: "Side", required: true },
  { key: "lots", label: "Lots", required: true },
  { key: "entry", label: "Entry", required: true },
  { key: "exit", label: "Exit", required: false },
  { key: "closed", label: "Close time", required: false },
  { key: "pnl", label: "PnL", required: false },
  { key: "commission", label: "Commission", required: false },
];

function readText(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result ?? ""));
    reader.onerror = () => reject(reader.error ?? new Error("cannot read the file"));
    reader.readAsText(file);
  });
}

export interface JournalImportDialogProps {
  baseUrl?: string;
  /** The panel's selected account, absent for "all" and groups. */
  accountId?: string;
  onClose: () => void;
  onImported: () => void;
}

export function JournalImportDialog({
  baseUrl = ocdBaseUrl(),
  accountId,
  onClose,
  onImported,
}: JournalImportDialogProps) {
  const [csv, setCsv] = useState("");
  const [preview, setPreview] = useState<ImportPreview | null>(null);
  const [mapping, setMapping] = useState<ImportMapping>({});
  const [report, setReport] = useState<ImportReport | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const operation = useRef(0);

  const pick = async (file: File | undefined): Promise<void> => {
    if (!file) return;
    const seq = ++operation.current;
    setBusy(true);
    setError(null);
    setReport(null);
    setPreview(null);
    try {
      const text = await readText(file);
      const answer = await journalApi.previewImport(text, baseUrl);
      if (seq !== operation.current) return;
      setCsv(text);
      setPreview(answer);
      setMapping(answer.mapping);
    } catch (problem) {
      if (seq !== operation.current) return;
      setError(problem instanceof Error ? problem.message : "cannot read the CSV");
      setPreview(null);
    } finally {
      if (seq === operation.current) setBusy(false);
    }
  };

  const run = async (): Promise<void> => {
    if (!preview) return;
    const seq = ++operation.current;
    setBusy(true);
    setError(null);
    try {
      const answer = await journalApi.importCsv(
        accountId ? { csv, mapping, accountId } : { csv, mapping },
        baseUrl,
      );
      if (seq !== operation.current) return;
      setReport(answer);
      if (answer.imported > 0) onImported();
    } catch (problem) {
      if (seq !== operation.current) return;
      setError(problem instanceof Error ? problem.message : "import failed");
    } finally {
      if (seq === operation.current) setBusy(false);
    }
  };

  return (
    <div
      role="dialog"
      aria-label="Import journal CSV"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4"
    >
      <div className="flex max-h-[92vh] w-[720px] max-w-full flex-col rounded-control border border-outline bg-card shadow-2xl">
        <div className="flex items-center justify-between border-b border-outline px-3 py-2">
          <h2 className="text-sm font-semibold text-foreground">Import CSV</h2>
          <button
            type="button"
            onClick={onClose}
            aria-label="Close import"
            className="text-muted-foreground hover:text-foreground"
          >
            <X className="icon-md" />
          </button>
        </div>

        <div className="min-h-0 flex-1 space-y-3 overflow-y-auto px-3 py-2">
          <input
            type="file"
            aria-label="CSV file"
            accept=".csv,text/csv"
            onChange={(event) => void pick(event.target.files?.[0])}
            className="text-[11px] text-foreground"
          />
          {busy && <p className="text-xs text-muted-foreground">Working…</p>}
          {error && (
            <p role="alert" className="text-xs text-destructive">
              {error}
            </p>
          )}

          {preview && (
            <>
              <p className="text-[10px] text-muted-foreground">
                {preview.saved
                  ? "The mapping saved for this file shape is applied."
                  : "Columns guessed from the header; correct them if needed."}
              </p>
              <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
                {FIELDS.map((field) => (
                  <label key={field.key} className="flex flex-col gap-0.5 text-[10px] text-muted-foreground">
                    {field.label}
                    {field.required ? " *" : ""}
                    <select
                      aria-label={`${field.label} column`}
                      value={mapping[field.key] ?? ""}
                      onChange={(event) =>
                        setMapping((current) => ({
                          ...current,
                          [field.key]: event.target.value || undefined,
                        }))
                      }
                      className="rounded-control border border-outline bg-transparent px-1 py-0.5 text-[11px] text-foreground focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-primary"
                    >
                      <option value="">—</option>
                      {preview.headers.map((header) => (
                        <option key={header} value={header}>
                          {header}
                        </option>
                      ))}
                    </select>
                  </label>
                ))}
              </div>

              <div className="overflow-x-auto rounded-control border border-outline">
                <table className="w-full text-[10px]">
                  <thead className="bg-secondary/40 text-muted-foreground">
                    <tr className="text-left">
                      {preview.headers.map((header) => (
                        <th key={header} className="px-2 py-1 font-medium">
                          {header}
                        </th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {preview.rows.map((row, index) => (
                      <tr key={index} className="border-t border-outline">
                        {preview.headers.map((header, column) => (
                          <td key={header} className="px-2 py-0.5 tabular-nums">
                            {row[column] ?? ""}
                          </td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>

              <button
                type="button"
                onClick={() => void run()}
                disabled={busy}
                className="rounded-control bg-primary px-3 py-1 text-[11px] font-medium text-primary-foreground disabled:opacity-50"
              >
                Import
              </button>
            </>
          )}

          {report && (
            <div aria-label="Import report" className="space-y-1 text-[11px]">
              <p>
                Imported <span className="tabular-nums">{report.imported}</span> · skipped{" "}
                <span className="tabular-nums">{report.skipped}</span> · failed{" "}
                <span className="tabular-nums">{report.failed}</span>
              </p>
              {report.errors.length > 0 && (
                <ul className="list-disc pl-4 text-destructive">
                  {report.errors.map((row) => (
                    <li key={row.row}>
                      Row {row.row}: {row.message}
                    </li>
                  ))}
                </ul>
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
