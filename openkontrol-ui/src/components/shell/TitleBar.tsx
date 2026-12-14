import "@fontsource/montserrat/latin-700.css";
import { appWindow } from "@tauri-apps/api/window";
import { Minus, Square, X } from "lucide-react";
import { isDesktop } from "../../lib/api";
import { useStore } from "../../stores/useStore";
import { StatusDot } from "../ui/Badge";

function control(fn: () => void) {
  if (!isDesktop) return;
  void fn();
}

export default function TitleBar() {
  const online = useStore((s) => s.restLatencyMs !== null);
  const streaming = useStore((s) => s.wsConnected);
  const live = online && streaming;

  return (
    <header className="titlebar" data-tauri-drag-region>
      <div
        className="flex items-center gap-2.5 pl-4 pr-3 h-full"
        data-tauri-drag-region
      >
        <img src="/openkontrol.svg" width={23} height={23} alt="" />
        <span
          className="text-[13.5px] font-bold tracking-[0.035em] text-white" style={{ fontFamily: "Montserrat, sans-serif" }}
          data-tauri-drag-region
        >
          OPENKONTROL
        </span>
        <span className="label hidden sm:inline" style={{ marginLeft: 2 }}>
          bridge
        </span>
      </div>

      <div
        className="flex-1 h-full"
        data-tauri-drag-region
        onDoubleClick={() => control(() => appWindow.toggleMaximize())}
      />

      <div className="flex items-center gap-2 pr-3">
        <span className="badge" title={live ? "REST + WebSocket healthy" : online ? "REST polling, WebSocket down" : "Bridge unreachable"}>
          <StatusDot
            tone={live ? "ok" : online ? "warn" : "err"}
            pulse={live}
          />
          {live ? "Live" : online ? "Polling" : "Offline"}
        </span>
      </div>

      {isDesktop && (
        <div className="flex items-center h-full">
          <button
            className="h-full w-[46px] grid place-items-center text-lo hover:text-hi hover:bg-raised transition-colors"
            onClick={() => control(() => appWindow.minimize())}
            aria-label="Minimize"
          >
            <Minus size={14} />
          </button>
          <button
            className="h-full w-[46px] grid place-items-center text-lo hover:text-hi hover:bg-raised transition-colors"
            onClick={() => control(() => appWindow.toggleMaximize())}
            aria-label="Maximize"
          >
            <Square size={11} />
          </button>
          <button
            className="h-full w-[46px] grid place-items-center text-lo hover:text-white hover:bg-[#c42b1c] transition-colors"
            onClick={() => control(() => appWindow.close())}
            aria-label="Close"
          >
            <X size={14} />
          </button>
        </div>
      )}
    </header>
  );
}
