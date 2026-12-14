import type { ReactNode } from "react";

export function EmptyState({
  icon,
  title,
  hint,
  action,
  className = "",
}: {
  icon?: ReactNode;
  title: string;
  hint?: string;
  action?: ReactNode;
  className?: string;
}) {
  return (
    <div className={`flex flex-col items-center justify-center text-center gap-2 px-6 py-10 ${className}`}>
      {icon && <div className="text-faint mb-1">{icon}</div>}
      <div className="text-[14px] font-semibold text-mid">{title}</div>
      {hint && <div className="text-[12px] text-lo max-w-[48ch] leading-relaxed">{hint}</div>}
      {action && <div className="mt-2">{action}</div>}
    </div>
  );
}
