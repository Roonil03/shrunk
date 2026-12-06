import { useEffect, useId, useRef, useState } from "react";
import { ArrowUpRight, RefreshCw } from "lucide-react";
import { AnimatedCounter } from "@/components/ui/animated-counter";

type Point = { ts: number; value: number };
type Measurements = {
  points: Point[];
  rawBytes: number;
  compressedBytes: number;
  count: number;
  updatedAt: number | null;
  codec: string | null;
  stale: boolean;
};

const integer = new Intl.NumberFormat("en-US");
const date = new Intl.DateTimeFormat(undefined, {
  day: "2-digit",
  month: "short",
  year: "numeric",
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hourCycle: "h23",
  timeZoneName: "short",
});
const clock = new Intl.DateTimeFormat(undefined, {
  hour: "2-digit",
  minute: "2-digit",
  hourCycle: "h23",
});
const clockWithSeconds = new Intl.DateTimeFormat(undefined, {
  hour: "2-digit",
  minute: "2-digit",
  second: "2-digit",
  hourCycle: "h23",
});
const localZone =
  new Intl.DateTimeFormat(undefined, { timeZoneName: "short" })
    .formatToParts(new Date())
    .find((part) => part.type === "timeZoneName")?.value ?? "";

function readMeasurements(value: unknown): Measurements {
  if (!value || typeof value !== "object") {
    throw new Error("Invalid measurement response");
  }
  const data = value as Measurements;
  if (
    !Array.isArray(data.points) ||
    !data.points.every(
      (point) =>
        point &&
        Number.isSafeInteger(point.ts) &&
        point.ts > 0 &&
        point.ts <= 8.64e15 &&
        Number.isFinite(point.value) &&
        point.value > 0,
    ) ||
    ![data.rawBytes, data.compressedBytes, data.count].every(
      (n) => Number.isSafeInteger(n) && n >= 0,
    ) ||
    !(
      data.updatedAt === null ||
      (Number.isSafeInteger(data.updatedAt) &&
        data.updatedAt > 0 &&
        data.updatedAt <= 8.64e15)
    ) ||
    !(data.codec === null || typeof data.codec === "string") ||
    typeof data.stale !== "boolean"
  ) {
    throw new Error("Invalid measurement response");
  }
  return { ...data, points: [...data.points].sort((a, b) => a.ts - b.ts) };
}

export function FluxChart({ points }: { points: Point[] }) {
  const titleId = useId();
  const descId = useId();
  const fillId = `flux-fill-${useId().replace(/:/g, "")}`;
  const element = useRef<SVGSVGElement>(null);
  const [width, setWidth] = useState(900);

  useEffect(() => {
    const svg = element.current;
    if (!svg) return;
    const observer = new ResizeObserver((entries) => {
      setWidth(Math.max(240, entries[0].contentRect.width));
    });
    observer.observe(svg);
    return () => observer.disconnect();
  }, []);

  const first = points[0];
  const last = points[points.length - 1];
  const logs = points.map((point) => Math.log10(point.value));
  const low = Math.min(...logs);
  const high = Math.max(...logs);
  const padding = Math.max((high - low) * 0.16, 0.08);
  const min = low - padding;
  const range = high + padding - min;
  const right = width - 18;
  const baseline = 186;
  const x = (ts: number) =>
    64 + ((ts - first.ts) / Math.max(last.ts - first.ts, 1)) * (right - 64);
  const y = (value: number) =>
    22 + (1 - (Math.log10(value) - min) / range) * 164;

  // A missing minute stays a gap instead of implying an observation there.
  const path = points
    .map(
      (point, index) =>
        `${index === 0 || point.ts - points[index - 1].ts > 60_000 ? "M" : "L"}${x(point.ts).toFixed(2)},${y(point.value).toFixed(2)}`,
    )
    .join(" ");

  // Build closed area segments matching each contiguous observation run.
  const areaSegments: string[] = [];
  let segStart = 0;
  for (let i = 0; i < points.length; i++) {
    const isEnd =
      i === points.length - 1 || points[i + 1].ts - points[i].ts > 60_000;
    if (isEnd) {
      if (i > segStart) {
        const segPoints = points.slice(segStart, i + 1);
        const top = segPoints
          .map(
            (pt, idx) =>
              `${idx === 0 ? "M" : "L"}${x(pt.ts).toFixed(2)},${y(pt.value).toFixed(2)}`,
          )
          .join(" ");
        const endX = x(segPoints[segPoints.length - 1].ts).toFixed(2);
        const startX = x(segPoints[0].ts).toFixed(2);
        areaSegments.push(`${top} L${endX},${baseline} L${startX},${baseline} Z`);
      }
      segStart = i + 1;
    }
  }

  return (
    <svg
      ref={element}
      className="flux-chart"
      viewBox={`0 0 ${width} 236`}
      role="img"
      aria-labelledby={`${titleId} ${descId}`}
    >
      <title id={titleId}>Observed GOES solar X-ray flux</title>
      <desc id={descId}>
        {points.length} observations, from {date.format(first.ts)} to{" "}
        {date.format(last.ts)}. Flux ranges from {(10 ** low).toExponential(2)}{" "}
        to {(10 ** high).toExponential(2)} watts per square metre. The vertical
        scale is logarithmic. Gaps indicate missing observations.
      </desc>
      <defs>
        <linearGradient id={fillId} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0%" stopColor="#3EE6B5" stopOpacity="0.24" />
          <stop offset="100%" stopColor="#3EE6B5" stopOpacity="0.0" />
        </linearGradient>
      </defs>
      {[0, 0.5, 1].map((fraction) => {
        const level = 22 + fraction * 164;
        return (
          <g key={fraction}>
            <line
              className="flux-grid"
              x1="64"
              x2={right}
              y1={level}
              y2={level}
            />
            <text x="54" y={level + 4} textAnchor="end">
              {(10 ** (min + range * (1 - fraction))).toExponential(1)}
            </text>
          </g>
        );
      })}
      {areaSegments.map((d, idx) => (
        <path key={idx} d={d} fill={`url(#${fillId})`} />
      ))}
      <path className="flux-line" d={path} />
      <circle
        className="flux-point-halo"
        cx={x(last.ts)}
        cy={y(last.value)}
        r="7"
      />
      <circle
        className="flux-point"
        cx={x(last.ts)}
        cy={y(last.value)}
        r="3.25"
      />
      <text x="64" y="218">
        {clock.format(first.ts)}
      </text>
      <text x={right} y="218" textAnchor="end">
        {clock.format(last.ts)}
        {localZone ? ` ${localZone}` : ""}
      </text>
    </svg>
  );
}

export default function LiveDemo() {
  const [data, setData] = useState<Measurements | null>(null);
  const [failed, setFailed] = useState(false);
  const [loading, setLoading] = useState(true);
  const [refreshed, setRefreshed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const [now, setNow] = useState(Date.now());
  const [checkedAt, setCheckedAt] = useState<number | null>(null);

  useEffect(() => {
    let disposed = false;
    let timer: ReturnType<typeof setTimeout>;
    let feedbackTimer: ReturnType<typeof setTimeout>;
    let controller: AbortController;
    let manual = attempt > 0;

    const poll = async () => {
      const isManual = manual;
      manual = false;
      const started = Date.now();
      controller = new AbortController();
      const timeout = setTimeout(() => controller.abort(), 15_000);
      setLoading(true);
      setRefreshed(false);
      try {
        const endpoint = isManual
          ? `/api/demo?refresh=${started}`
          : "/api/demo";
        const response = await fetch(endpoint, {
          signal: controller.signal,
          cache: "no-store",
        });
        if (!response.ok) throw new Error("Measurements unavailable");
        const result = readMeasurements(await response.json());
        if (isManual) {
          const elapsed = Date.now() - started;
          if (elapsed < 350) {
            await new Promise((resolve) => setTimeout(resolve, 350 - elapsed));
          }
        }
        if (!disposed) {
          setData(result);
          setFailed(false);
          setCheckedAt(Date.now());
          if (isManual) {
            setRefreshed(true);
            feedbackTimer = setTimeout(() => {
              if (!disposed) setRefreshed(false);
            }, 1800);
          }
        }
      } catch {
        if (!disposed) setFailed(true);
      } finally {
        clearTimeout(timeout);
        if (!disposed) {
          setLoading(false);
          setNow(Date.now());
          timer = setTimeout(poll, 60_000);
        }
      }
    };
    void poll();
    return () => {
      disposed = true;
      clearTimeout(timer);
      clearTimeout(feedbackTimer);
      controller?.abort();
    };
  }, [attempt]);

  const points = data?.points ?? [];
  const latest = points[points.length - 1];
  const stale =
    !!data &&
    (data.stale || failed || (!!latest && now - latest.ts > 10 * 60_000));
  const status = !data
    ? failed
      ? "Unavailable"
      : "Connecting"
    : !latest
      ? "Waiting for observations"
      : stale
        ? "Delayed data"
        : "Live observations";
  const ratio =
    data && data.compressedBytes > 0
      ? data.rawBytes / data.compressedBytes
      : null;
  const maxBytes = Math.max(data?.rawBytes ?? 0, data?.compressedBytes ?? 0, 1);

  return (
    <section
      id="live"
      aria-labelledby="live-title"
      className="border-t border-white/[0.08] py-20 sm:py-24"
    >
      <div className="mx-auto max-w-[1140px] px-5 sm:px-6">
        <div className="mb-10 grid gap-5 lg:grid-cols-12 lg:items-end">
          <div className="lg:col-span-6">
            <h2
              id="live-title"
              className="font-display text-3xl font-semibold tracking-[-0.03em] text-[#F4F7FA] sm:text-4xl"
              style={{ textWrap: "balance" }}
            >
              Live NOAA solar X-ray feed
            </h2>
          </div>
          <p className="text-[15.5px] leading-relaxed text-[#9BA7B4] lg:col-span-6">
            The GOES weather satellite measures solar X-ray flux (radiant energy
            per area) in the 0.1 to 0.8 nm band. This demo pulls readings from
            NOAA SWPC every minute, seals them into shrunk v3 blocks, and
            compares raw and compressed byte sizes.
          </p>
        </div>

        <div className="panel overflow-hidden rounded-2xl">
          <div className="flex flex-wrap items-center justify-between gap-3 border-b border-white/[0.08] bg-white/[0.02] px-5 py-3.5 sm:px-6">
            <span
              role="status"
              className={`inline-flex items-center gap-2.5 font-mono text-xs ${
                stale || failed ? "text-[#F4B956]" : "text-[#3EE6B5]"
              }`}
            >
              <span className="relative flex size-2">
                {!stale && !failed && data && (
                  <span className="absolute inline-flex h-full w-full animate-ping rounded-full bg-[#3EE6B5] opacity-60 motion-reduce:hidden" />
                )}
                <span className="relative inline-flex size-2 rounded-full bg-current" />
              </span>
              {status}
            </span>

            <button
              type="button"
              disabled={loading}
              onClick={() => setAttempt((value) => value + 1)}
              className="inline-flex cursor-pointer items-center gap-2 rounded-lg border border-white/12 bg-white/[0.04] px-3 py-1.5 font-mono text-xs text-[#D6E0EA] transition-colors hover:border-white/25 hover:bg-white/[0.08] hover:text-white disabled:cursor-wait disabled:opacity-60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#3EE6B5]/60"
            >
              <RefreshCw
                className={`size-3.5 ${loading ? "animate-spin" : ""}`}
                aria-hidden="true"
              />
              {loading ? "Refreshing..." : refreshed ? "Refreshed" : "Refresh"}
            </button>
          </div>

          {latest ? (
            <>
              <div className="flex flex-wrap items-end justify-between gap-4 px-5 pt-6 pb-2 sm:px-6">
                <div>
                  <span className="text-xs font-medium text-[#7F8E9F]">
                    Latest X-ray flux
                  </span>
                  <p className="mt-1 font-mono text-2xl font-medium tracking-tight text-[#F4F7FA] tabular-nums sm:text-3xl">
                    {latest.value.toExponential(3)}{" "}
                    <span className="text-sm font-normal text-[#8E9BA9]">
                      W/m²
                    </span>
                  </p>
                </div>
                <p className="font-mono text-xs text-[#8E9BA9]">
                  Observed{" "}
                  <time
                    dateTime={new Date(latest.ts).toISOString()}
                    className="text-[#D2DCE6]"
                  >
                    {date.format(latest.ts)}
                  </time>
                </p>
              </div>

              {stale && (
                <p className="mx-5 mt-3 rounded-lg border border-[#F4B956]/25 bg-[#F4B956]/10 px-3.5 py-2.5 text-[13.5px] text-[#F7D08A] sm:mx-6">
                  The feed is delayed. Showing the latest stored observations
                  while automatic checks continue.
                </p>
              )}

              <figure className="mx-4 mt-4 mb-6 sm:mx-6">
                <FluxChart points={points} />
                <figcaption className="mt-2 font-mono text-[11px] text-[#7F8E9F]">
                  Solar X-ray flux (W/m², logarithmic scale),{" "}
                  {integer.format(points.length)} plotted observations
                </figcaption>
              </figure>
            </>
          ) : (
            <div className="flex min-h-[268px] flex-col justify-center px-6 py-10">
              <p className="text-base font-medium text-[#EAF1F7]">
                {!data
                  ? failed
                    ? "Could not reach the measurement service."
                    : "Fetching solar observations..."
                  : "No solar observations are stored yet."}
              </p>
              <span className="mt-1.5 text-sm text-[#8E9BA9]">
                {failed
                  ? "Click Refresh to try again, or leave this page open for automatic retries."
                  : "The chart will appear as soon as measurements arrive."}
              </span>
            </div>
          )}

          {data && data.count > 0 && (
            <div className="grid gap-8 border-t border-white/[0.08] bg-white/[0.015] px-5 py-6 sm:px-6 lg:grid-cols-12 lg:items-center">
              <div
                className="space-y-4 lg:col-span-6"
                aria-label="Actual storage size comparison"
              >
                <div>
                  <div className="mb-2 flex items-baseline justify-between gap-3 font-mono text-xs text-[#8E9BA9]">
                    <span>Raw readings</span>
                    <b className="font-medium text-[#D6E0EA] tabular-nums">
                      {integer.format(data.rawBytes)} B
                    </b>
                  </div>
                  <span className="block h-2 overflow-hidden rounded-full bg-white/[0.07]">
                    <span
                      className="block h-full rounded-full bg-white/30 transition-[width] duration-500"
                      style={{ width: `${(data.rawBytes / maxBytes) * 100}%` }}
                    />
                  </span>
                </div>
                <div>
                  <div className="mb-2 flex items-baseline justify-between gap-3 font-mono text-xs text-[#8E9BA9]">
                    <span>shrunk v3 blocks</span>
                    <b className="font-medium text-[#3EE6B5] tabular-nums">
                      {integer.format(data.compressedBytes)} B
                    </b>
                  </div>
                  <span className="block h-2 overflow-hidden rounded-full bg-white/[0.07]">
                    <span
                      className="block h-full rounded-full bg-[#3EE6B5] transition-[width] duration-500"
                      style={{
                        width: `${(data.compressedBytes / maxBytes) * 100}%`,
                      }}
                    />
                  </span>
                </div>
              </div>

              <dl className="grid grid-cols-2 gap-4 sm:grid-cols-3 lg:col-span-6">
                <div className="rounded-xl border border-white/[0.07] bg-white/[0.02] px-4 py-3">
                  <dt className="font-mono text-[11px] text-[#7F8E9F]">
                    Stored readings
                  </dt>
                  <dd className="mt-1 font-mono text-lg font-medium text-[#F4F7FA]">
                    <AnimatedCounter value={data.count} />
                  </dd>
                </div>
                <div className="rounded-xl border border-white/[0.07] bg-white/[0.02] px-4 py-3">
                  <dt className="font-mono text-[11px] text-[#7F8E9F]">
                    Compression ratio
                  </dt>
                  <dd className="mt-1 font-mono text-lg font-medium text-[#3EE6B5]">
                    {ratio === null ? (
                      "Pending"
                    ) : (
                      <AnimatedCounter value={ratio} decimals={2} suffix="x" />
                    )}
                  </dd>
                </div>
                <div className="col-span-2 rounded-xl border border-white/[0.07] bg-white/[0.02] px-4 py-3 sm:col-span-1">
                  <dt className="font-mono text-[11px] text-[#7F8E9F]">
                    Latest block codec
                  </dt>
                  <dd className="mt-1 font-mono text-sm font-medium text-[#EAF1F7]">
                    {data.codec ?? "Not yet sealed"}
                  </dd>
                </div>
              </dl>
            </div>
          )}

          <div className="flex flex-wrap items-center justify-between gap-3 border-t border-white/[0.08] px-5 py-3.5 font-mono text-[11px] text-[#7F8E9F] sm:px-6">
            <a
              href="https://www.swpc.noaa.gov/products/goes-x-ray-flux"
              target="_blank"
              rel="noopener noreferrer"
              className="inline-flex items-center gap-1 text-[#A5B4C3] transition-colors hover:text-[#3EE6B5]"
            >
              Source: NOAA SWPC / GOES
              <ArrowUpRight className="size-3" aria-hidden="true" />
            </a>
            <span>
              {data?.updatedAt ? (
                <>
                  Archive updated{" "}
                  <time dateTime={new Date(data.updatedAt).toISOString()}>
                    {date.format(data.updatedAt)}
                  </time>
                  {checkedAt ? (
                    <>, checked {clockWithSeconds.format(checkedAt)}</>
                  ) : null}
                </>
              ) : (
                "Observation timestamps are in local time"
              )}
            </span>
          </div>
        </div>

        <p className="mt-4 text-[13.5px] text-[#7F8E9F]">
          Raw size counts timestamps and values, while stored size includes
          block headers and checksums. This live demo picks either Gorilla or
          raw encoding per block, so the ratio shifts with the incoming signal.
        </p>
      </div>
    </section>
  );
}
