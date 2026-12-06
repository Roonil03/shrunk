import { useEffect, useId, useRef, useState } from "react";
import { ArrowUpRight, RefreshCw } from "lucide-react";
import { AnimatedCounter, Section } from "@/components/rare-ui";

type Point = { ts: number; value: number };
type Measurements = { points: Point[]; rawBytes: number; compressedBytes: number; count: number; updatedAt: number | null; codec: string | null; stale: boolean };

const intFmt = new Intl.NumberFormat("en-US");
const fmtDate = new Intl.DateTimeFormat(undefined, { day: "2-digit", month: "short", year: "numeric", hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23", timeZoneName: "short" });
const fmtClock = new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
const fmtSec = new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23" });
const zone = new Intl.DateTimeFormat(undefined, { timeZoneName: "short" }).formatToParts(new Date()).find((p) => p.type === "timeZoneName")?.value ?? "";

function readMeasurements(v: unknown): Measurements {
  const d = v as Measurements;
  const okTs = (t: unknown) => typeof t === "number" && Number.isSafeInteger(t) && t > 0 && t <= 8.64e15;
  if (!d || typeof d !== "object" || !Array.isArray(d.points) || !d.points.every((p) => p && okTs(p.ts) && Number.isFinite(p.value) && p.value > 0) ||
    ![d.rawBytes, d.compressedBytes, d.count].every((n) => Number.isSafeInteger(n) && n >= 0) ||
    !(d.updatedAt === null || okTs(d.updatedAt)) || !(d.codec === null || typeof d.codec === "string") || typeof d.stale !== "boolean") {
    throw new Error("Invalid measurement response");
  }
  return { ...d, points: [...d.points].sort((a, b) => a.ts - b.ts) };
}

export function FluxChart({ points }: { points: Point[] }) {
  const [titleId, descId, fillId] = [useId(), useId(), `ff-${useId().replace(/:/g, "")}`];
  const ref = useRef<SVGSVGElement>(null);
  const [width, setWidth] = useState(900);
  useEffect(() => {
    if (!ref.current) return;
    const ro = new ResizeObserver((e) => setWidth(Math.max(240, e[0].contentRect.width)));
    ro.observe(ref.current);
    return () => ro.disconnect();
  }, []);

  const [first, last] = [points[0], points[points.length - 1]];
  const logs = points.map((p) => Math.log10(p.value));
  const [low, high] = [Math.min(...logs), Math.max(...logs)];
  const pad = Math.max((high - low) * 0.16, 0.08);
  const [min, range, right] = [low - pad, high - low + pad * 2, width - 18];
  const x = (ts: number) => 64 + ((ts - first.ts) / Math.max(last.ts - first.ts, 1)) * (right - 64);
  const y = (v: number) => 22 + (1 - (Math.log10(v) - min) / range) * 164;
  const path = points.map((p, i) => `${i === 0 || p.ts - points[i - 1].ts > 60_000 ? "M" : "L"}${x(p.ts).toFixed(2)},${y(p.value).toFixed(2)}`).join(" ");
  const areas: string[] = [];
  for (let i = 0, s = 0; i < points.length; i++) {
    if (i === points.length - 1 || points[i + 1].ts - points[i].ts > 60_000) {
      if (i > s) {
        const seg = points.slice(s, i + 1);
        areas.push(`${seg.map((p, k) => `${k ? "L" : "M"}${x(p.ts).toFixed(2)},${y(p.value).toFixed(2)}`).join(" ")} L${x(seg[seg.length - 1].ts).toFixed(2)},186 L${x(seg[0].ts).toFixed(2)},186 Z`);
      }
      s = i + 1;
    }
  }

  return (
    <svg ref={ref} className="flux-chart" viewBox={`0 0 ${width} 236`} role="img" aria-labelledby={`${titleId} ${descId}`}>
      <title id={titleId}>Observed GOES solar X-ray flux</title>
      <desc id={descId}>{points.length} observations, from {fmtDate.format(first.ts)} to {fmtDate.format(last.ts)}. Range {(10 ** low).toExponential(2)} to {(10 ** high).toExponential(2)} W/m². Logarithmic scale.</desc>
      <defs><linearGradient id={fillId} x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stopColor="#3EE6B5" stopOpacity="0.24" /><stop offset="100%" stopColor="#3EE6B5" stopOpacity="0" /></linearGradient></defs>
      {[0, 0.5, 1].map((f) => <g key={f}><line className="flux-grid" x1="64" x2={right} y1={22 + f * 164} y2={22 + f * 164} /><text x="54" y={26 + f * 164} textAnchor="end">{(10 ** (min + range * (1 - f))).toExponential(1)}</text></g>)}
      {areas.map((d, i) => <path key={i} d={d} fill={`url(#${fillId})`} />)}
      <path className="flux-line" d={path} />
      <circle className="flux-point-halo" cx={x(last.ts)} cy={y(last.value)} r="7" />
      <circle className="flux-point" cx={x(last.ts)} cy={y(last.value)} r="3.25" />
      <text x="64" y="218">{fmtClock.format(first.ts)}</text>
      <text x={right} y="218" textAnchor="end">{fmtClock.format(last.ts)}{zone ? ` ${zone}` : ""}</text>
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
    let dead = false, manual = attempt > 0;
    let timer: ReturnType<typeof setTimeout>, fb: ReturnType<typeof setTimeout>, ctrl: AbortController;
    const poll = async () => {
      const isManual = manual; manual = false;
      const t0 = Date.now();
      ctrl = new AbortController();
      const abortTimer = setTimeout(() => ctrl.abort(), 15_000);
      setLoading(true); setRefreshed(false);
      try {
        const res = await fetch(isManual ? `/api/demo?refresh=${t0}` : "/api/demo", { signal: ctrl.signal, cache: "no-store" });
        if (!res.ok) throw new Error();
        const parsed = readMeasurements(await res.json());
        if (isManual && Date.now() - t0 < 350) await new Promise((r) => setTimeout(r, 350 - (Date.now() - t0)));
        if (!dead) {
          setData(parsed); setFailed(false); setCheckedAt(Date.now());
          if (isManual) { setRefreshed(true); fb = setTimeout(() => !dead && setRefreshed(false), 1800); }
        }
      } catch { if (!dead) setFailed(true); }
      finally { clearTimeout(abortTimer); if (!dead) { setLoading(false); setNow(Date.now()); timer = setTimeout(poll, 60_000); } }
    };
    void poll();
    return () => { dead = true; clearTimeout(timer); clearTimeout(fb); ctrl?.abort(); };
  }, [attempt]);

  const points = data?.points ?? [], latest = points[points.length - 1];
  const stale = !!data && (data.stale || failed || (!!latest && now - latest.ts > 10 * 60_000));
  const status = !data ? (failed ? "Unavailable" : "Connecting") : !latest ? "Waiting for observations" : stale ? "Delayed data" : "Live observations";
  const ratio = data && data.compressedBytes > 0 ? data.rawBytes / data.compressedBytes : null;
  const maxBytes = Math.max(data?.rawBytes ?? 0, data?.compressedBytes ?? 0, 1);

  return (
    <Section id="live" title="Live NOAA solar X-ray feed" desc="The GOES weather satellite measures solar X-ray flux (radiant energy per area) in the 0.1 to 0.8 nm band. This demo pulls readings from NOAA SWPC every minute, seals them into shrunk v3 blocks, and compares raw and compressed byte sizes.">
      <div className="panel overflow-hidden rounded-2xl">
        <div className="flex flex-wrap items-center justify-between gap-3 border-b border-white/[0.08] bg-white/[0.02] px-5 py-3.5 sm:px-6">
          <span role="status" className={`inline-flex items-center gap-2.5 font-mono text-xs ${stale || failed ? "text-[#F4B956]" : "text-[#3EE6B5]"}`}>
            <span className="relative flex size-2">{!stale && !failed && data && <span className="absolute inline-flex h-full w-full animate-ping rounded-full bg-[#3EE6B5] opacity-60 motion-reduce:hidden" />}<span className="relative inline-flex size-2 rounded-full bg-current" /></span>
            {status}
          </span>
          <button type="button" disabled={loading} onClick={() => setAttempt((v) => v + 1)} className="inline-flex cursor-pointer items-center gap-2 rounded-lg border border-white/12 bg-white/[0.04] px-3 py-1.5 font-mono text-xs text-[#D6E0EA] hover:border-white/25 hover:text-white disabled:cursor-wait disabled:opacity-60">
            <RefreshCw className={`size-3.5 ${loading ? "animate-spin" : ""}`} aria-hidden />{loading ? "Refreshing..." : refreshed ? "Refreshed" : "Refresh"}
          </button>
        </div>
        {latest ? (
          <>
            <div className="flex flex-wrap items-end justify-between gap-4 px-5 pt-6 pb-2 sm:px-6">
              <div><span className="text-xs font-medium text-[#7F8E9F]">Latest X-ray flux</span><p className="mt-1 font-mono text-2xl font-medium tracking-tight text-[#F4F7FA] tabular-nums sm:text-3xl">{latest.value.toExponential(3)} <span className="text-sm font-normal text-[#8E9BA9]">W/m²</span></p></div>
              <p className="font-mono text-xs text-[#8E9BA9]">Observed <time dateTime={new Date(latest.ts).toISOString()} className="text-[#D2DCE6]">{fmtDate.format(latest.ts)}</time></p>
            </div>
            {stale && <p className="mx-5 mt-3 rounded-lg border border-[#F4B956]/25 bg-[#F4B956]/10 px-3.5 py-2.5 text-[13.5px] text-[#F7D08A] sm:mx-6">The feed is delayed. Showing the latest stored observations while automatic checks continue.</p>}
            <figure className="mx-4 mt-4 mb-6 sm:mx-6"><FluxChart points={points} /><figcaption className="mt-2 font-mono text-[11px] text-[#7F8E9F]">Solar X-ray flux (W/m², logarithmic scale), {intFmt.format(points.length)} plotted observations</figcaption></figure>
          </>
        ) : (
          <div className="flex min-h-[268px] flex-col justify-center px-6 py-10">
            <p className="text-base font-medium text-[#EAF1F7]">{!data ? (failed ? "Could not reach the measurement service." : "Fetching solar observations...") : "No solar observations are stored yet."}</p>
            <span className="mt-1.5 text-sm text-[#8E9BA9]">{failed ? "Click Refresh to try again, or leave this page open for automatic retries." : "The chart will appear as soon as measurements arrive."}</span>
          </div>
        )}
        {data && data.count > 0 && (
          <div className="grid gap-8 border-t border-white/[0.08] bg-white/[0.015] px-5 py-6 sm:px-6 lg:grid-cols-12 lg:items-center">
            <div className="space-y-4 lg:col-span-6" aria-label="Actual storage size comparison">
              {[["Raw readings", data.rawBytes, "bg-white/30", "text-[#D6E0EA]"], ["shrunk v3 blocks", data.compressedBytes, "bg-[#3EE6B5]", "text-[#3EE6B5]"]].map(([lbl, bytes, bar, txt]) => (
                <div key={String(lbl)}>
                  <div className="mb-2 flex justify-between font-mono text-xs text-[#8E9BA9]"><span>{lbl}</span><b className={`font-medium tabular-nums ${txt}`}>{intFmt.format(Number(bytes))} B</b></div>
                  <span className="block h-2 overflow-hidden rounded-full bg-white/[0.07]"><span className={`block h-full rounded-full transition-[width] duration-500 ${bar}`} style={{ width: `${(Number(bytes) / maxBytes) * 100}%` }} /></span>
                </div>
              ))}
            </div>
            <dl className="grid grid-cols-2 gap-4 sm:grid-cols-3 lg:col-span-6">
              <div className="stat"><dt className="font-mono text-[11px] text-[#7F8E9F]">Stored readings</dt><dd className="mt-1 font-mono text-lg font-medium text-[#F4F7FA]"><AnimatedCounter value={data.count} /></dd></div>
              <div className="stat"><dt className="font-mono text-[11px] text-[#7F8E9F]">Compression ratio</dt><dd className="mt-1 font-mono text-lg font-medium text-[#3EE6B5]">{ratio === null ? "Pending" : <AnimatedCounter value={ratio} decimals={2} suffix="x" />}</dd></div>
              <div className="stat col-span-2 sm:col-span-1"><dt className="font-mono text-[11px] text-[#7F8E9F]">Latest block codec</dt><dd className="mt-1 font-mono text-sm font-medium text-[#EAF1F7]">{data.codec ?? "Not yet sealed"}</dd></div>
            </dl>
          </div>
        )}
        <div className="flex flex-wrap items-center justify-between gap-3 border-t border-white/[0.08] px-5 py-3.5 font-mono text-[11px] text-[#7F8E9F] sm:px-6">
          <a href="https://www.swpc.noaa.gov/products/goes-x-ray-flux" target="_blank" rel="noopener noreferrer" className="inline-flex items-center gap-1 text-[#A5B4C3] hover:text-[#3EE6B5]">Source: NOAA SWPC / GOES <ArrowUpRight className="size-3" aria-hidden /></a>
          <span>{data?.updatedAt ? <>Archive updated <time dateTime={new Date(data.updatedAt).toISOString()}>{fmtDate.format(data.updatedAt)}</time>{checkedAt ? <>, checked {fmtSec.format(checkedAt)}</> : null}</> : "Observation timestamps are in local time"}</span>
        </div>
      </div>
      <p className="mt-4 text-[13.5px] text-[#7F8E9F]">Raw size counts timestamps and values, while stored size includes block headers and checksums. This live demo picks either Gorilla or raw encoding per block, so the ratio shifts with the incoming signal.</p>
    </Section>
  );
}
