import { Camera, Copy, Download, Link2 } from "lucide-react";
import { useState } from "react";
import { cn } from "../../lib/utils.ts";
import { toast } from "../../services/toast.ts";
import {
  clipboardImageUnavailableReason,
  copySnapshotImage,
  copySnapshotLink,
  downloadSnapshot,
  snapshotCapabilities,
  type SnapshotCapabilities,
} from "./chart-snapshot.ts";

const MENU_WIDTH = 208;

function MenuRow({
  icon,
  label,
  disabled = false,
  title,
  onClick,
}: {
  icon: React.ReactNode;
  label: string;
  disabled?: boolean;
  title: string;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      title={title}
      className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-xs text-foreground hover:bg-secondary disabled:opacity-40 disabled:hover:bg-transparent"
    >
      <span className="flex h-3.5 w-3.5 items-center justify-center text-muted-foreground">
        {icon}
      </span>
      <span className="truncate">{label}</span>
    </button>
  );
}

/**
 * Top-bar camera: download the chart as PNG, copy the image or copy a link.
 * Items the browser cannot perform stay visible but disabled, each with the
 * reason in its tooltip.
 */
export function ChartSnapshotMenu({ symbol, timeframe }: { symbol: string; timeframe: string }) {
  const [open, setOpen] = useState(false);
  const [anchor, setAnchor] = useState({ top: 0, left: 0 });
  const [caps, setCaps] = useState<SnapshotCapabilities>({
    download: false,
    copyImage: false,
    copyLink: false,
  });

  const toggle = (button: HTMLButtonElement) => {
    if (open) {
      setOpen(false);
      return;
    }
    const rect = button.getBoundingClientRect();
    setAnchor({ top: rect.bottom + 4, left: Math.max(4, rect.right - MENU_WIDTH) });
    setCaps(snapshotCapabilities());
    setOpen(true);
  };

  const run = async (action: () => Promise<boolean>, success: string, failure: string) => {
    setOpen(false);
    const ok = await action();
    if (ok) toast.success("Snapshot", success);
    else toast.error("Snapshot", failure);
  };

  const copy = async () => {
    setOpen(false);
    if (await copySnapshotImage()) {
      toast.success("Snapshot", "Chart image copied");
      return;
    }
    // The write was attempted and refused: say why, and copy the page link
    // while we are at it so the click is not wasted.
    const reason = clipboardImageUnavailableReason();
    if (await copySnapshotLink()) {
      toast.info("Snapshot", `${reason}. The page link was copied instead`);
      return;
    }
    toast.error("Snapshot", reason);
  };

  return (
    <div className="relative shrink-0">
      <button
        type="button"
        onClick={(event) => toggle(event.currentTarget)}
        aria-label="Chart snapshot"
        aria-expanded={open}
        title="Chart snapshot"
        className={cn(
          "rounded-md p-1.5 transition-colors focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-primary",
          open ? "bg-secondary text-foreground" : "text-muted-foreground hover:bg-secondary hover:text-foreground",
        )}
      >
        <Camera className="h-4 w-4" />
      </button>

      {open && (
        <>
          <div className="fixed inset-0 z-40" onClick={() => setOpen(false)} />
          <div
            className="fixed z-50 overflow-hidden rounded-lg border border-border bg-card/95 py-1 shadow-2xl backdrop-blur-xl"
            style={{ top: anchor.top, left: anchor.left, width: MENU_WIDTH }}
          >
            <div className="px-3 py-1 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
              Chart snapshot
            </div>
            <MenuRow
              icon={<Download className="h-3.5 w-3.5" />}
              label="Download image"
              disabled={!caps.download}
              title={caps.download ? "Save the chart as PNG" : "This browser cannot save files from the page"}
              onClick={() => run(() => downloadSnapshot(symbol, timeframe), "Chart downloaded", "Could not export the chart")}
            />
            <MenuRow
              icon={<Copy className="h-3.5 w-3.5" />}
              label="Copy image"
              disabled={!caps.copyImage}
              title={
                caps.copyImage
                  ? "Copy the chart PNG to the clipboard"
                  : clipboardImageUnavailableReason()
              }
              onClick={copy}
            />
            <MenuRow
              icon={<Link2 className="h-3.5 w-3.5" />}
              label="Copy link"
              disabled={!caps.copyLink}
              title={caps.copyLink ? "Copy a link to this page" : "Clipboard access is unavailable in this browser"}
              onClick={() => run(copySnapshotLink, "Page link copied", "This browser cannot copy to the clipboard")}
            />
          </div>
        </>
      )}
    </div>
  );
}
