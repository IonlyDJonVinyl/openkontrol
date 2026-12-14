import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { DraftJournal, type DraftRevision } from "./draftJournal";

export function useDraftJournal<T>(key: string, decode: (value: unknown) => T, create: () => T) {
  const [recovery] = useState(() => {
    try {
      const journal = new DraftJournal(window.localStorage, key, decode);
      const { entries, damaged } = journal.read();
      return { journal, draft: entries[0]?.record.draft ?? create(),
        message: damaged ? (entries.length ? "Recovered the last readable draft." : "Saved draft could not be recovered.") : "" };
    } catch {
      return { journal: null, draft: create(), message: "Draft storage is unavailable. Save a file to keep your changes." };
    }
  });
  const [draft, setDraft] = useState(recovery.draft);
  const [storageMessage, setStorageMessage] = useState(recovery.message);
  const [checkpoints, setCheckpoints] = useState<DraftRevision<T>[]>(() => {
    try { return recovery.journal?.checkpoints() ?? []; }
    catch { return []; }
  });
  function checkpoint() {
    try {
      if (!recovery.journal) throw new Error("Storage unavailable");
      setCheckpoints(recovery.journal.checkpoint(draft));
      setStorageMessage("");
    } catch {
      setStorageMessage("Checkpoint could not be saved. Export a project file to keep this version.");
    }
  }
  const current = useRef(draft);
  useLayoutEffect(() => { current.current = draft; }, [draft]);
  useEffect(() => {
    const journal = recovery.journal;
    if (!journal || draft === recovery.draft) return;
    const flush = () => {
      try { journal.write(current.current); }
      catch { setStorageMessage("Autosave failed. Save a file to keep your changes."); }
    };
    const timer = window.setTimeout(flush, 180);
    window.addEventListener("pagehide", flush);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("pagehide", flush);
      if (current.current === draft) flush();
    };
  }, [draft, recovery]);

  return { draft, setDraft, storageMessage, checkpoints, checkpoint };
}
