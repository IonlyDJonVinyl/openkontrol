import type { ButtonHTMLAttributes } from "react";
import { cn } from "../../lib/cn";

type Variant = "default" | "primary" | "ghost" | "outline" | "danger";

// Full class names, not `btn-${variant}`: Tailwind only emits component-layer
// classes it can see literally in the source.
const VARIANT_CLASS: Record<Variant, string> = {
  default: "",
  primary: "btn-primary",
  ghost: "btn-ghost",
  outline: "btn-outline",
  danger: "btn-danger",
};

export function Button({
  variant = "default",
  size,
  className,
  type = "button",
  ...props
}: ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: Variant;
  size?: "sm" | "icon";
}) {
  return (
    <button
      type={type}
      className={cn(
        "btn",
        VARIANT_CLASS[variant],
        size === "sm" && "btn-sm",
        size === "icon" && "btn-icon",
        className,
      )}
      {...props}
    />
  );
}
