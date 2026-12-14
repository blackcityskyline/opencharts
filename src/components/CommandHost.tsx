/** Mounts the dispatcher and the palette once per terminal (44.1). */

import { useEffect } from "react";
import { installCommandDispatcher } from "../lib/commands.ts";
import { CommandPalette } from "./CommandPalette.tsx";
import { HotkeyEditor } from "./HotkeyEditor.tsx";

export function CommandHost() {
  useEffect(() => {
    installCommandDispatcher();
  }, []);
  return (
    <>
      <CommandPalette />
      <HotkeyEditor />
    </>
  );
}
