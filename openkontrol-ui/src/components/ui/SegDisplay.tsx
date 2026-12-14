/**
 * Segmented (7-segment) numeric display - the OpenKontrol signature readout.
 *
 * ShowKontrol and the CDJ front panels read as hardware because the numbers
 * are drawn as lit segments, not rendered text. This does the same, with the
 * geometry a real display uses: each segment is a hexagon whose ends taper to
 * a point, so adjacent segments meet as clean mitred joints instead of
 * overlapping rounded blobs. Unlit segments stay faintly visible so every
 * digit keeps its "8" silhouette - a real 7-seg is never a blank void.
 *
 * `value` is expected already formatted (e.g. "127.45", "02:13:14", "---.--").
 * Digits, `-`, `A`-`F` render as segments; `.` and `:` render as separators in
 * a narrow slot; anything else renders as a blank digit-width slot.
 */

export type SegTone = "white" | "green" | "red" | "amber" | "dim" | "faint";

const TONE: Record<SegTone, string> = {
  white: "#e8ebef",
  green: "#3ddc87",
  red: "#ff5a5f",
  amber: "#ffb43a",
  dim: "#8a919c",
  faint: "#4a515b",
};

/** Unlit segment - present but recessive, so the 8-silhouette reads. Kept
 *  low: at small sizes a brighter ghost smears into a grey haze behind the
 *  number, which is what makes a segment display look dirty rather than dark. */
const UNLIT = "rgba(255,255,255,0.038)";

// --- Digit geometry -------------------------------------------------------
// A 12x20 cell. Horizontal segments run between the two vertical rails, so
// every joint lands on a shared point and mitres cleanly. Everything stays
// inside the viewBox - the previous version let the right-hand segments run
// 0.2 units past the edge, which clipped them on every digit.
const W = 12;
const H = 20;
const T = 2.05; // segment thickness
const XL = 1.6; // left rail centre
const XR = W - 1.6; // right rail centre
const YT = 1.6; // top rail centre
const YM = H / 2; // middle rail centre
const YB = H - 1.6; // bottom rail centre
const GAP = 0.62; // inset at each end, creating the dark seam between segments

/** Hexagon with tapered ends, horizontal. */
function hSeg(x0: number, x1: number, cy: number): string {
  const a = x0 + GAP;
  const b = x1 - GAP;
  const h = T / 2;
  return [
    `${a + h},${cy - h}`,
    `${b - h},${cy - h}`,
    `${b},${cy}`,
    `${b - h},${cy + h}`,
    `${a + h},${cy + h}`,
    `${a},${cy}`,
  ].join(" ");
}

/** Hexagon with tapered ends, vertical. */
function vSeg(y0: number, y1: number, cx: number): string {
  const a = y0 + GAP;
  const b = y1 - GAP;
  const h = T / 2;
  return [
    `${cx - h},${a + h}`,
    `${cx},${a}`,
    `${cx + h},${a + h}`,
    `${cx + h},${b - h}`,
    `${cx},${b}`,
    `${cx - h},${b - h}`,
  ].join(" ");
}

const SEGMENTS: { id: string; points: string }[] = [
  { id: "a", points: hSeg(XL, XR, YT) },
  { id: "b", points: vSeg(YT, YM, XR) },
  { id: "c", points: vSeg(YM, YB, XR) },
  { id: "d", points: hSeg(XL, XR, YB) },
  { id: "e", points: vSeg(YM, YB, XL) },
  { id: "f", points: vSeg(YT, YM, XL) },
  { id: "g", points: hSeg(XL, XR, YM) },
];

/** Which segments are lit for each character. */
const MASK: Record<string, string> = {
  "0": "abcdef",
  "1": "bc",
  "2": "abged",
  "3": "abgcd",
  "4": "fgbc",
  "5": "afgcd",
  "6": "afgedc",
  "7": "abc",
  "8": "abcdefg",
  "9": "abfgcd",
  A: "abcefg",
  b: "cdefg",
  C: "adef",
  d: "bcdeg",
  E: "adefg",
  F: "aefg",
  "-": "g",
  _: "d",
};

const digitWidth = (height: number) => (height * W) / H;
/** Separators get a narrow slot - a full digit width around a dot reads as a
 *  hole in the number. Real displays give the point almost no width. */
const sepWidth = (height: number) => (height * W) / H * 0.4;

function Digit({ char, color, height, glow }: { char: string; color: string; height: number; glow: boolean }) {
  const lit = MASK[char] ?? "";
  return (
    <svg
      width={digitWidth(height)}
      height={height}
      viewBox={`0 0 ${W} ${H}`}
      style={{ display: "block", flexShrink: 0 }}
      aria-hidden="true"
    >
      {/* Unlit layer first, so lit segments always sit on top. */}
      {SEGMENTS.map((s) => (
        <polygon key={`u-${s.id}`} points={s.points} fill={UNLIT} />
      ))}
      <g style={glow ? { filter: `drop-shadow(0 0 1.2px ${color}66)` } : undefined}>
        {SEGMENTS.filter((s) => lit.includes(s.id)).map((s) => (
          <polygon key={s.id} points={s.points} fill={color} />
        ))}
      </g>
    </svg>
  );
}

/** Decimal point, or a two-dot colon - both in the narrow separator slot. */
function Separator({
  kind,
  color,
  height,
  glow,
}: {
  kind: "dot" | "colon";
  color: string;
  height: number;
  glow: boolean;
}) {
  const r = 1.15;
  return (
    <svg
      width={sepWidth(height)}
      height={height}
      viewBox={`0 0 ${W * 0.4} ${H}`}
      style={{ display: "block", flexShrink: 0 }}
      aria-hidden="true"
    >
      <g style={glow ? { filter: `drop-shadow(0 0 1.2px ${color}66)` } : undefined}>
        {kind === "dot" ? (
          <circle cx={W * 0.2} cy={YB} r={r} fill={color} />
        ) : (
          <>
            {/* A colon is two dots, level with the middle of each half - the
                previous single top dot didn't read as a colon in timecode. */}
            <circle cx={W * 0.2} cy={H * 0.32} r={r} fill={color} />
            <circle cx={W * 0.2} cy={H * 0.68} r={r} fill={color} />
          </>
        )}
      </g>
    </svg>
  );
}

export function SegDisplay({
  value,
  tone = "white",
  height = 26,
  gap = 0.07,
  glow = true,
}: {
  value: string;
  tone?: SegTone;
  /** Display height in px - width derives from the segment cell aspect. */
  height?: number;
  /** Gap between characters as a fraction of the digit height. */
  gap?: number;
  glow?: boolean;
}) {
  const color = TONE[tone];
  const gapPx = Math.max(1, Math.round(height * gap));
  return (
    <span
      className="seg"
      style={{
        display: "inline-flex",
        alignItems: "center",
        gap: gapPx,
        lineHeight: 1,
        whiteSpace: "nowrap",
        userSelect: "none",
      }}
      // The rendered glyphs are decorative SVG; expose the real value to
      // screen readers and to anything scraping the DOM for tests.
      role="img"
      aria-label={value}
    >
      {Array.from(value).map((ch, i) => {
        if (ch === ".") return <Separator key={i} kind="dot" color={color} height={height} glow={glow} />;
        if (ch === ":") return <Separator key={i} kind="colon" color={color} height={height} glow={glow} />;
        if (MASK[ch] === undefined) {
          return (
            <span
              key={i}
              style={{ width: digitWidth(height), height, display: "block", flexShrink: 0 }}
            />
          );
        }
        return <Digit key={i} char={ch} color={color} height={height} glow={glow} />;
      })}
    </span>
  );
}
