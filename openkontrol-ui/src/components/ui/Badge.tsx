import type { ReactNode } from "react";
import { cn } from "../../lib/cn";

export type Tone = "neutral" | "ok" | "warn" | "err" | "primary" | "sync";

const TONE_CLASS: Record<Tone, string> = {
  neutral: "",
  ok: "badge-ok",
  warn: "badge-warn",
  err: "badge-err",
  primary: "badge-primary",
  sync: "badge-sync",
};

const DOT_COLOR: Record<Tone, string> = {
  neutral: "var(--text-3)",
  ok: "var(--ok)",
  warn: "var(--warn)",
  err: "var(--err)",
  primary: "var(--primary)",
  sync: "var(--sync)",
};

export function StatusDot({
  tone = "neutral",
  pulse = false,
  size = 7,
}: {
  tone?: Tone;
  pulse?: boolean;
  size?: number;
}) {
  const color = DOT_COLOR[tone];
  return (
    <span
      aria-hidden="true"
      style={{
        width: size,
        height: size,
        borderRadius: 999,
        background: color,
        boxShadow: tone === "neutral" ? "none" : `0 0 9px ${color}99`,
        flexShrink: 0,
        display: "inline-block",
        animation: pulse ? "dot-pulse 2.4s ease-in-out infinite" : undefined,
      }}
    />
  );
}

export function Badge({
  tone = "neutral",
  dot = false,
  pulse = false,
  children,
  className,
  title,
}: {
  tone?: Tone;
  dot?: boolean;
  pulse?: boolean;
  children: ReactNode;
  className?: string;
  title?: string;
}) {
  return (
    <span className={cn("badge", TONE_CLASS[tone], className)} title={title}>
      {dot && <StatusDot tone={tone} pulse={pulse} />}
      {children}
    </span>
  );
}
