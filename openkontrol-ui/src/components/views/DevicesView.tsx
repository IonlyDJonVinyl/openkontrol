import { useMemo } from "react";
import { MonitorSpeaker } from "lucide-react";
import { formatModel, useStore } from "../../stores/useStore";
import { mac, timeOfDay } from "../../lib/format";
import { Panel } from "../ui/Panel";
import { Badge, StatusDot } from "../ui/Badge";
import { EmptyState } from "../ui/EmptyState";

export default function DevicesView() {
  const devices = useStore((s) => s.devices);

  const sorted = useMemo(
    () =>
      [...devices].sort((a, b) => {
        if (a.connected !== b.connected) return a.connected ? -1 : 1;
        return (a.player_number ?? 99) - (b.player_number ?? 99);
      }),
    [devices],
  );
  const online = sorted.filter((d) => d.connected).length;

  return (
    <div className="p-4 xl:p-5">
      <Panel
        title="Pro DJ Link devices"
        actions={
          <Badge tone={online ? "ok" : "neutral"} dot pulse={online > 0}>
            {online} online
          </Badge>
        }
      >
        {sorted.length === 0 ? (
          <EmptyState
            icon={<MonitorSpeaker size={22} strokeWidth={1.5} />}
            title="No devices discovered"
            hint="Players announce themselves on UDP port 50000. Check that this machine is on the same network as the CDJs."
          />
        ) : (
          <div className="overflow-x-auto">
            <table className="table min-w-[880px]">
              <thead>
                <tr>
                  <th>Player</th>
                  <th>Model</th>
                  <th>Name</th>
                  <th>IP address</th>
                  <th>MAC</th>
                  <th>Firmware</th>
                  <th>Last seen</th>
                  <th className="text-right">Link</th>
                </tr>
              </thead>
              <tbody>
                {sorted.map((d) => (
                  <tr key={d.id}>
                    <td>
                      <span
                        className="mono text-[14px] font-bold text-white"
                      >
                        {d.player_number ?? "—"}
                      </span>
                    </td>
                    <td className="text-[13px] text-white">{formatModel(d.model)}</td>
                    <td className="text-[13px]">{d.device_name || "—"}</td>
                    <td className="mono text-[12px]">{d.ip}</td>
                    <td className="mono text-[11.5px] text-[var(--text-3)]">{mac(d.mac)}</td>
                    <td className="mono text-[11.5px] text-[var(--text-3)]">
                      {d.firmware_version === "unknown" ? "—" : d.firmware_version}
                    </td>
                    <td className="mono text-[11.5px] text-[var(--text-3)]">{timeOfDay(d.last_seen)}</td>
                    <td>
                      <div className="flex items-center justify-end gap-2">
                        <StatusDot tone={d.connected ? "ok" : "err"} pulse={d.connected} />
                        <span className="text-[12px] text-[var(--text-2)]">
                          {d.connected ? "connected" : "lost"}
                        </span>
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </Panel>
    </div>
  );
}
