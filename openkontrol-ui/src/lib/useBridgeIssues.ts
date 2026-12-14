import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/tauri";
import { isDesktop } from "./api";

export function useBridgeIssues() {
  const [issues, setIssues] = useState<Record<string, string>>({});
  useEffect(() => {
    if (!isDesktop) return;
    let disposed = false;
    async function poll() {
      try {
        const next = await invoke<Record<string, string>>("bridge_issues");
        if (!disposed) setIssues(next);
      } catch {
        // Older desktop builds do not expose the diagnostics command.
      }
    }
    void poll();
    const timer = window.setInterval(poll, 1000);
    return () => {
      disposed = true;
      window.clearInterval(timer);
    };
  }, []);
  return Object.entries(issues);
}
