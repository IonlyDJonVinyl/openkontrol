import type { ReactNode } from "react";

export default function TopBar({
  title,
  subtitle,
  actions,
}: {
  title: string;
  subtitle?: string;
  actions?: ReactNode;
}) {
  return (
    <div className="flex items-end gap-4 min-h-[64px] px-5 pt-3 pb-3 border-b border-line shrink-0">
      <div className="min-w-0">
        <h1 className="text-[18px] font-bold tracking-[-0.01em] text-white leading-tight">
          {title}
        </h1>
        {subtitle && (
          <p className="text-[12.5px] text-[var(--text-2)] mt-0.5 truncate">{subtitle}</p>
        )}
      </div>
      {actions && (
        <div className="ml-auto flex items-center gap-2">{actions}</div>
      )}
    </div>
  );
}
