/** @type {import('tailwindcss').Config} */
export default {
  content: ["./index.html", "./src/**/*.{js,ts,jsx,tsx}"],
  theme: {
    extend: {
      colors: {
        app: "var(--bg)",
        surface: "var(--surface)",
        panel: "var(--panel)",
        raised: "var(--raised)",
        hover: "var(--hover)",
        line: "var(--border)",
        "line-strong": "var(--border-strong)",
        hi: "var(--text)",
        mid: "var(--text-2)",
        lo: "var(--text-3)",
        faint: "var(--text-4)",
        primary: "var(--primary)",
        "primary-hi": "var(--primary-hi)",
        onair: "var(--onair)",
        master: "var(--master)",
        ok: "var(--ok)",
        warn: "var(--warn)",
        err: "var(--err)",
        sync: "var(--sync)",
      },
      fontFamily: {
        sans: [
          "Inter Variable",
          "Inter",
          "Segoe UI Variable",
          "Segoe UI",
          "system-ui",
          "sans-serif",
        ],
        mono: [
          "JetBrains Mono Variable",
          "JetBrains Mono",
          "Cascadia Mono",
          "Consolas",
          "monospace",
        ],
      },
      borderRadius: {
        sm: "4px",
        DEFAULT: "6px",
        md: "6px",
        lg: "8px",
        xl: "10px",
      },
      fontSize: {
        "2xs": ["9px", "1"],
        xs: ["10px", "1.1"],
        sm: ["11px", "1.2"],
        base: ["13px", "1.35"],
      },
      transitionTimingFunction: {
        out: "cubic-bezier(0.16, 1, 0.3, 1)",
      },
    },
  },
  plugins: [],
};
