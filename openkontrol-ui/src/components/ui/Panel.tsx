import type { ReactNode } from "react";
import { cn } from "../../lib/cn";

export function Panel({
  title,
  actions,
  children,
  className,
  bodyClassName,
}: {
  title?: string;
  actions?: ReactNode;
  children: ReactNode;
  className?: string;
  bodyClassName?: string;
}) {
  return (
    <section className={cn("panel flex flex-col min-h-0 min-w-0", className)}>
      {(title || actions) && (
        <header className="panel-head">
          {title && <span className="label">{title}</span>}
          {actions && (
            <div className="ml-auto flex items-center gap-2">{actions}</div>
          )}
        </header>
      )}
      <div className={cn("flex-1 min-h-0 min-w-0", bodyClassName)}>{children}</div>
    </section>
  );
}

export function Row({
  label,
  children,
  title,
}: {
  label: string;
  children: ReactNode;
  title?: string;
}) {
  return (
    <div
      className="flex items-center justify-between gap-3 px-4 py-2 min-h-[30px]"
      title={title}
    >
      <span className="label truncate">{label}</span>
      <div className="flex items-center gap-2 shrink-0">{children}</div>
    </div>
  );
}

export function Group({ label }: { label: string }) {
  return (
    <div className="flex items-center gap-2 px-4 pt-3 pb-1.5">
      <span className="label" style={{ color: "var(--text-4)" }}>
        {label}
      </span>
      <div className="flex-1 h-px" style={{ background: "var(--border)" }} />
    </div>
  );
}

export function Val({
  children,
  tone = "hi",
}: {
  children: ReactNode;
  tone?: "hi" | "mid" | "ok" | "warn" | "err" | "primary" | "faint";
}) {
  const color = {
    hi: "var(--text)",
    mid: "var(--text-2)",
    ok: "var(--ok)",
    warn: "var(--warn)",
    err: "var(--err)",
    primary: "var(--primary-hi)",
    faint: "var(--text-4)",
  }[tone];
  return (
    <span className="mono text-[12px] font-medium" style={{ color }}>
      {children}
    </span>
  );
}
