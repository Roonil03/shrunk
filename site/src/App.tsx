import { useEffect, useRef, useState } from "react";
import { ArrowDown, ArrowRight, ArrowUpRight, Pause, Play } from "lucide-react";
import { GooeyNav } from "@/components/ui/gooey-nav";
import { AnimatedCounter } from "@/components/ui/animated-counter";
import { CodeBlock } from "@/components/ui/code-block";
import { Faq, type FaqItem } from "@/components/ui/faq";
import { ScrollProgress } from "@/components/ui/scroll-progress";
import LiveDemo from "@/components/live-demo";
import { BlockWalkthrough } from "@/components/block-walkthrough";

const NAV_SECTIONS = [
  { id: "live", label: "Live", href: "#live" },
  { id: "pipeline", label: "Pipeline", href: "#pipeline" },
  { id: "headers", label: "Headers", href: "#headers" },
  { id: "codecs", label: "Codecs", href: "#codecs" },
  { id: "build", label: "Start", href: "#build" },
  { id: "faq", label: "FAQ", href: "#faq" },
];

const SERIES_SAMPLES = [
  {
    key: "cpu.load",
    block: "series/cpu.load, block 42",
    codec: "gorilla-rle",
    tMin: "14:00:00",
    tMax: "14:17:03",
    count: 1024,
    vMin: "0.31",
    vMax: "0.89",
    sum: "592.4",
    rawLabel: "3.1 MiB",
    storedLabel: "1.3 MiB",
    storedPct: 43.5,
    ratio: 2.3,
    note: "Noisy floating-point load readings across 200,000 points.",
  },
  {
    key: "requests.total",
    block: "series/requests.total, block 87",
    codec: "predictor",
    tMin: "14:00:00",
    tMax: "14:17:03",
    count: 1024,
    vMin: "140,210",
    vMax: "141,233",
    sum: "144.1M",
    rawLabel: "3.1 MiB",
    storedLabel: "64.2 KiB",
    storedPct: 2.1,
    ratio: 48.7,
    note: "Monotonic counter with steady deltas across 200,000 points.",
  },
  {
    key: "setpoint",
    block: "series/thermostat.setpoint, block 19",
    codec: "rle",
    tMin: "14:00:00",
    tMax: "14:17:03",
    count: 1024,
    vMin: "21.0",
    vMax: "21.5",
    sum: "21,632.0",
    rawLabel: "3.1 MiB",
    storedLabel: "14.7 KiB",
    storedPct: 0.6,
    ratio: 212.0,
    note: "Flat thermostat setpoint runs across 200,000 points.",
  },
] as const;

const HEADER_FIELDS = [
  {
    key: "t_min, t_max",
    desc: "First and last 64-bit timestamp in the block",
    bytes: 16,
    tone: "#3EE6B5",
  },
  {
    key: "v_min, v_max",
    desc: "Lowest and highest value, ignored if NaN (missing or invalid numbers) is present",
    bytes: 16,
    tone: "#2AB592",
  },
  {
    key: "sum",
    desc: "Sum of all finite values for header-only averages",
    bytes: 8,
    tone: "#218C73",
  },
  {
    key: "crc32 x 2",
    desc: "Two CRC-32 checksums (codes that catch corruption) for header and payload",
    bytes: 8,
    tone: "#4FA3E3",
  },
  {
    key: "count",
    desc: "Number of readings stored in the block",
    bytes: 4,
    tone: "#7C8FA6",
  },
  {
    key: "payload_len",
    desc: "Byte length of the compressed payload that follows",
    bytes: 4,
    tone: "#5D6F85",
  },
  {
    key: "codec, flags",
    desc: "Codec ID, valid-sum flag, and NaN flag",
    bytes: 2,
    tone: "#47576B",
  },
] as const;

const CODEC_ROWS = [
  {
    series: "cpu.load",
    codec: "gorilla-rle, predictor",
    points: "200,000",
    stored: "1.3 MiB",
    ratio: "2.3x",
    barPct: 12,
  },
  {
    series: "requests.total",
    codec: "predictor",
    points: "200,000",
    stored: "64.2 KiB",
    ratio: "48.7x",
    barPct: 54,
  },
  {
    series: "thermostat.setpoint",
    codec: "rle",
    points: "200,000",
    stored: "14.7 KiB",
    ratio: "212.0x",
    barPct: 100,
  },
] as const;

const CODE_TABS = [
  {
    label: "CLI demo",
    filename: "shell",
    language: "bash",
    highlightLines: [4, 7],
    code: `git clone https://github.com/shrunk-db/shrunk.git
cd shrunk
cargo build --release
./target/release/shrunk demo

# Output on release build:
# seeded 3 series x 200000 points in 76 ms; file 1.4 MiB (6.5x smaller)
# blocks: 196 total, 2 visited, 2 decoded, 194 skipped`,
  },
  {
    label: "Rust library",
    filename: "src/main.rs",
    language: "rust",
    highlightLines: [5, 11],
    code: `use shrunk::{Agg, Db, Point};

fn main() -> shrunk::Result<()> {
    let mut db = Db::open("./metrics.shrunk")?;
    db.append("cpu.load", &[Point::new(1_735_905_600_000, 0.42)])?;
    db.flush()?;

    // Answered straight from 58-byte block headers when blocks are full:
    let stats = db.aggregate("cpu.load", 0, i64::MAX, Agg::Avg)?;
    println!("avg = {:?}", stats);
    Ok(())
}`,
  },
  {
    label: "HTTP service",
    filename: "service.sh",
    language: "bash",
    highlightLines: [1, 5],
    code: `docker build -t shrunk-server .
docker run --rm -p 8080:8080 -v "$PWD/data:/data" shrunk-server

# Write and query over HTTP:
curl -sS http://127.0.0.1:8080/healthz`,
  },
] as const;

const FAQ_ITEMS: FaqItem[] = [
  {
    id: "why-1024",
    question: "Why seal blocks every 1,024 readings?",
    answer:
      "1,024 readings (16 KiB raw) is large enough for Gorilla, RLE, and predictor codecs to find tight patterns, yet small enough that a narrow time query only unpacks one or two blocks. At 58 bytes per block, header overhead stays at 0.45 bits per reading.",
  },
  {
    id: "crash-safety",
    question: "What happens if the process crashes before a block seals?",
    answer:
      "Every write appends to a write-ahead log (WAL, a crash-recovery journal) before returning. On reopen, shrunk replays valid WAL records, checks CRC-32 checksums on every sealed block, and truncates any torn tail automatically.",
  },
  {
    id: "why-not-gzip",
    question: "Why not just compress a CSV or JSON file with gzip?",
    answer:
      "Gzip treats the whole file as one opaque byte stream, so reading a 5-minute window means decompressing everything before it. shrunk compresses each 1,024-point block independently and indexes every block with a 58-byte summary header.",
  },
  {
    id: "nan-handling",
    question: "How does shrunk handle NaN or invalid readings?",
    answer:
      "Each 58-byte header carries explicit flags for valid sums and NaN presence. If a block contains NaN, shrunk disables min/max pruning on that block and falls back to exact per-point evaluation so queries never return wrong bounds.",
  },
  {
    id: "server-mode",
    question: "Is shrunk only an embedded library, or can I run it as a service?",
    answer:
      "Both. The core crate compiles into a zero-dependency Rust library and CLI binary. The repository also includes shrunk-server, an optional HTTP service and Docker image built on the same single-file storage engine.",
  },
];

export default function App() {
  const [activeNav, setActiveNav] = useState(0);
  const [scrolled, setScrolled] = useState(false);
  const [sunPlaying, setSunPlaying] = useState(false);
  const [heroSeriesIdx, setHeroSeriesIdx] = useState(0);
  const [activeFieldIdx, setActiveFieldIdx] = useState<number | null>(0);
  const [codeTabIdx, setCodeTabIdx] = useState(0);
  const [compactNav, setCompactNav] = useState(false);
  const sunRef = useRef<HTMLVideoElement>(null);

  useEffect(() => {
    const mq = window.matchMedia("(max-width: 639px)");
    const sync = () => setCompactNav(mq.matches);
    sync();
    mq.addEventListener("change", sync);
    return () => mq.removeEventListener("change", sync);
  }, []);

  useEffect(() => {
    const sun = sunRef.current;
    if (sun) {
      sun.muted = true;
      void sun.play().catch(() => {});
    }
  }, []);

  useEffect(() => {
    const ids = NAV_SECTIONS.map((item) => item.id);
    const update = () => {
      setScrolled(window.scrollY > 32);
      let next = 0;
      for (let i = 0; i < ids.length; i++) {
        const el = document.getElementById(ids[i]);
        if (el && el.getBoundingClientRect().top <= 120) next = i;
      }
      const atBottom =
        window.innerHeight + window.scrollY >=
        document.documentElement.scrollHeight - 4;
      if (atBottom) next = ids.length - 1;
      setActiveNav(next);
    };
    update();
    let raf = 0;
    const onScroll = () => {
      if (raf) return;
      raf = window.requestAnimationFrame(() => {
        raf = 0;
        update();
      });
    };
    window.addEventListener("scroll", onScroll, { passive: true });
    window.addEventListener("resize", onScroll);
    return () => {
      window.removeEventListener("scroll", onScroll);
      window.removeEventListener("resize", onScroll);
      if (raf) window.cancelAnimationFrame(raf);
    };
  }, []);

  const heroSeries = SERIES_SAMPLES[heroSeriesIdx];
  const activeCode = CODE_TABS[codeTabIdx];

  return (
    <div className="min-h-screen bg-[#06080B] text-[#F4F7FA]">
      {/* Top navigation bar with Rare UI GooeyNav */}
      <header
        className={`fixed inset-x-0 top-0 z-50 border-b transition-[background-color,border-color,backdrop-filter] duration-200 ${
          scrolled
            ? "border-white/[0.09] bg-[#06080B]/84 backdrop-blur-xl"
            : "border-white/[0.06] bg-[#06080B]/35 backdrop-blur-md"
        }`}
      >
        <div className="mx-auto flex h-[68px] max-w-[1140px] items-center justify-between gap-3 px-4 sm:px-6">
          <a
            href="/"
            aria-label="shrunk home"
            className="inline-flex shrink-0 items-center gap-2.5 text-[#F4F7FA] no-underline"
          >
            <img src="/logo.svg" alt="" width={26} height={26} />
            <span className="hidden font-display text-[19px] font-semibold tracking-[-0.02em] sm:inline">
              shrunk
            </span>
          </a>

          <div className="min-w-0 flex-1 flex justify-end sm:justify-center">
            <GooeyNav
              aria-label="Primary"
              size={compactNav ? "xs" : "sm"}
              items={NAV_SECTIONS.map(({ label, href }) => ({ label, href }))}
              value={activeNav}
              onChange={setActiveNav}
              activeColor="#3EE6B5"
              activeLabelColor="#041410"
              className="no-scrollbar"
            />
          </div>

          <a
            href="https://github.com/shrunk-db/shrunk"
            target="_blank"
            rel="noopener noreferrer"
            className="hidden shrink-0 items-center gap-1.5 rounded-lg border border-white/12 bg-white/[0.04] px-3 py-1.5 text-[13px] font-medium text-[#E8EEF4] transition-colors hover:border-[#3EE6B5]/40 hover:text-white md:inline-flex"
          >
            GitHub
            <ArrowUpRight className="size-3.5 text-[#8E9BA9]" aria-hidden="true" />
          </a>
        </div>
      </header>

      <main>
        {/* Hero with NASA SDO AIA 131 Å solar limb video */}
        <section className="relative flex min-h-[760px] flex-col justify-between overflow-hidden pt-[68px]">
          <video
            ref={sunRef}
            className="hero-sun"
            loop
            muted
            playsInline
            onPlay={() => setSunPlaying(true)}
            onPause={() => setSunPlaying(false)}
            preload="auto"
            poster="/solar-131-poster.jpg"
            aria-hidden="true"
            width={1024}
            height={1024}
          >
            <source
              src="/solar-131-av1.mp4"
              type='video/mp4; codecs="av01.0.08M.08"'
            />
            <source
              src="/solar-131-hevc.mp4"
              type='video/mp4; codecs="hvc1"'
            />
            <source src="/solar-131-h264.mp4" type="video/mp4" />
          </video>
          <div className="hero-scrim" aria-hidden="true" />

          <div className="relative z-10 mx-auto grid w-full max-w-[1140px] flex-1 items-center gap-10 px-5 pt-12 pb-12 sm:px-6 lg:grid-cols-12 lg:gap-12 lg:pt-16">
            <div className="lg:col-span-7">
              <p className="mb-4 font-mono text-xs tracking-wide text-[#3EE6B5]">
                Local Rust time-series engine · single-file storage
              </p>
              <h1
                className="font-display text-4xl leading-[1.04] font-semibold tracking-[-0.035em] text-white sm:text-5xl lg:text-[56px]"
                style={{ textWrap: "balance" }}
              >
                Store <span className="whitespace-nowrap">time-stamped</span>{" "}
                numbers in compressed blocks
              </h1>
              <p className="mt-5 max-w-[52ch] text-[17px] leading-[1.6] text-[#CFD9E3]">
                shrunk is a local Rust database for time series (numbers
                recorded with timestamps). It packs readings into blocks of
                1,024, tests applicable codecs (compression methods) to keep the
                smallest output, and writes a 58-byte header beside each block
                so most blocks stay compressed during queries.
              </p>

              <div className="mt-8 flex flex-wrap items-center gap-3">
                <a
                  href="https://github.com/shrunk-db/shrunk"
                  target="_blank"
                  rel="noopener noreferrer"
                  className="inline-flex items-center gap-2 rounded-lg bg-[#3EE6B5] px-5 py-3 text-[15px] font-semibold text-[#041410] transition-colors hover:bg-[#5CF0C5] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#3EE6B5] focus-visible:ring-offset-2 focus-visible:ring-offset-[#06080B]"
                >
                  View source on GitHub
                  <ArrowRight className="size-4" aria-hidden="true" />
                </a>
                <a
                  href="#live"
                  className="inline-flex items-center gap-2 rounded-lg border border-white/18 bg-[#0A1016]/65 px-5 py-3 text-[15px] font-medium text-[#EEF3F8] backdrop-blur-md transition-colors hover:border-white/35 hover:bg-[#101822]/85 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#3EE6B5]"
                >
                  See live NOAA feed
                  <ArrowDown className="size-4" aria-hidden="true" />
                </a>
              </div>

              <div className="mt-8 flex flex-wrap items-center gap-3 font-mono text-[11.5px] text-[#8E9BA9]">
                <span>NASA / SDO AIA 131 Å, extreme UV</span>
                <span aria-hidden="true" className="text-white/25">
                  ·
                </span>
                <button
                  type="button"
                  onClick={() => {
                    const sun = sunRef.current;
                    if (!sun) return;
                    if (sun.paused) void sun.play().catch(() => {});
                    else sun.pause();
                  }}
                  className="inline-flex cursor-pointer items-center gap-1.5 text-[#D2DCE6] transition-colors hover:text-[#3EE6B5] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#3EE6B5]/60"
                >
                  {sunPlaying ? (
                    <>
                      <Pause className="size-3" aria-hidden="true" />
                      Pause video
                    </>
                  ) : (
                    <>
                      <Play className="size-3" aria-hidden="true" />
                      Play video
                    </>
                  )}
                </button>
              </div>
            </div>

            {/* Interactive Sealed Block Inspector using Rare UI GooeyNav + AnimatedCounter */}
            <div className="lg:col-span-5">
              <div className="mb-3 flex items-center justify-between gap-2">
                <span className="font-mono text-[11px] text-[#8E9BA9]">
                  Inspect demo series
                </span>
                <GooeyNav
                  aria-label="Inspect demo series"
                  size="xs"
                  items={SERIES_SAMPLES.map((s) => s.key)}
                  value={heroSeriesIdx}
                  onChange={setHeroSeriesIdx}
                  activeColor="#3EE6B5"
                  activeLabelColor="#041410"
                />
              </div>

              <aside
                aria-label="Example sealed block header"
                className="panel overflow-hidden rounded-2xl backdrop-blur-xl"
              >
                <div className="flex items-center justify-between gap-3 border-b border-white/[0.08] bg-white/[0.025] px-5 py-3.5">
                  <span className="truncate font-mono text-xs text-[#EAF1F7]">
                    {heroSeries.block}
                  </span>
                  <span className="inline-flex shrink-0 items-center gap-1.5 font-mono text-xs text-[#3EE6B5]">
                    <span className="size-1.5 rounded-full bg-[#3EE6B5]" />
                    Sealed
                  </span>
                </div>

                <dl className="divide-y divide-dashed divide-white/[0.08] px-5 py-1.5 font-mono text-[12.5px]">
                  <div className="flex justify-between py-2">
                    <dt className="text-[#8E9BA9]">t_min .. t_max</dt>
                    <dd className="text-[#EAF1F7] tabular-nums">
                      {heroSeries.tMin} .. {heroSeries.tMax}
                    </dd>
                  </div>
                  <div className="flex justify-between py-2">
                    <dt className="text-[#8E9BA9]">count</dt>
                    <dd className="text-[#EAF1F7] tabular-nums">
                      {heroSeries.count.toLocaleString("en-US")}
                    </dd>
                  </div>
                  <div className="flex justify-between py-2">
                    <dt className="text-[#8E9BA9]">v_min .. v_max</dt>
                    <dd className="text-[#EAF1F7] tabular-nums">
                      {heroSeries.vMin} .. {heroSeries.vMax}
                    </dd>
                  </div>
                  <div className="flex justify-between py-2">
                    <dt className="text-[#8E9BA9]">sum</dt>
                    <dd className="text-[#EAF1F7] tabular-nums">
                      {heroSeries.sum}
                    </dd>
                  </div>
                  <div className="flex justify-between py-2">
                    <dt className="text-[#8E9BA9]">codec</dt>
                    <dd className="text-[#3EE6B5]">{heroSeries.codec}</dd>
                  </div>
                </dl>

                <div className="border-t border-white/[0.08] bg-white/[0.02] px-5 py-4">
                  <div className="flex items-baseline justify-between">
                    <span className="text-xs text-[#9BA7B4]">
                      Compression ratio
                    </span>
                    <span className="font-mono text-xl font-medium text-[#3EE6B5]">
                      <AnimatedCounter
                        value={heroSeries.ratio}
                        decimals={1}
                        suffix="x"
                      />
                    </span>
                  </div>
                  <div className="mt-3 space-y-2">
                    <div className="flex justify-between font-mono text-[11px] text-[#8E9BA9]">
                      <span>Raw {heroSeries.rawLabel}</span>
                      <span className="text-[#EAF1F7]">
                        Stored {heroSeries.storedLabel}
                      </span>
                    </div>
                    <div className="h-2 overflow-hidden rounded-full bg-white/[0.09]">
                      <div
                        className="h-full rounded-full bg-[#3EE6B5] transition-[width] duration-500 ease-out"
                        style={{ width: `${Math.max(heroSeries.storedPct, 2.5)}%` }}
                      />
                    </div>
                  </div>
                  <p className="mt-2.5 text-xs text-[#7F8E9F]">
                    {heroSeries.note}
                  </p>
                </div>
              </aside>
            </div>
          </div>

          {/* Bottom telemetry metrics ribbon using Rare UI AnimatedCounter */}
          <div className="relative z-10 border-t border-white/[0.08] bg-[#06080B]/75 backdrop-blur-md">
            <div className="mx-auto grid max-w-[1140px] grid-cols-1 gap-4 px-5 py-5 sm:grid-cols-3 sm:px-6">
              <div className="flex items-baseline gap-2.5 font-mono text-sm">
                <AnimatedCounter
                  value={6.5}
                  decimals={1}
                  suffix="x"
                  className="text-lg font-medium text-[#3EE6B5]"
                />
                <span className="text-[#B8C4D0]">
                  smaller file on <code className="text-[#EAF1F7]">shrunk demo</code>
                </span>
              </div>
              <div className="flex items-baseline gap-2.5 font-mono text-sm">
                <AnimatedCounter
                  value={2}
                  suffix=" / 196"
                  className="text-lg font-medium text-[#3EE6B5]"
                />
                <span className="text-[#B8C4D0]">
                  blocks decoded on 300s query
                </span>
              </div>
              <div className="flex items-baseline gap-2.5 font-mono text-sm">
                <AnimatedCounter
                  value={58}
                  suffix=" B"
                  className="text-lg font-medium text-[#3EE6B5]"
                />
                <span className="text-[#B8C4D0]">
                  header per 1,024 readings
                </span>
              </div>
            </div>
          </div>
        </section>

        {/* Section 1: Live NOAA feed */}
        <LiveDemo />

        {/* Section 2: Interactive pipeline walkthrough powered by Rare UI StepPlayer */}
        <BlockWalkthrough />

        {/* Section 3: 58-byte block header anatomy */}
        <section
          id="headers"
          aria-labelledby="headers-title"
          className="border-t border-white/[0.08] py-20 sm:py-24"
        >
          <div className="mx-auto max-w-[1140px] px-5 sm:px-6">
            <div className="mb-10 grid gap-5 lg:grid-cols-12 lg:items-end">
              <div className="lg:col-span-6">
                <h2
                  id="headers-title"
                  className="font-display text-3xl font-semibold tracking-[-0.03em] text-[#F4F7FA] sm:text-4xl"
                  style={{ textWrap: "balance" }}
                >
                  What goes into a 58-byte header
                </h2>
              </div>
              <p className="text-[15.5px] leading-relaxed text-[#9BA7B4] lg:col-span-6">
                After 1,024 readings, shrunk seals the block and writes a fixed
                58-byte header beside the compressed payload. Because sealed
                blocks never change, shrunk reads these fields directly instead
                of unpacking the payload.
              </p>
            </div>

            {/* Proportional visual byte map */}
            <div className="panel rounded-2xl p-5 sm:p-6">
              <div className="mb-3 flex items-center justify-between font-mono text-xs text-[#8E9BA9]">
                <span>Proportional byte layout (click a segment to inspect)</span>
                <span className="text-[#3EE6B5]">58 B total · 0.45 bits/reading</span>
              </div>

              <div className="flex h-10 w-full gap-1 overflow-hidden rounded-lg">
                {HEADER_FIELDS.map((field, idx) => {
                  const selected = activeFieldIdx === idx;
                  return (
                    <button
                      key={field.key}
                      type="button"
                      onClick={() => setActiveFieldIdx(idx)}
                      style={{
                        width: `${(field.bytes / 58) * 100}%`,
                        backgroundColor: field.tone,
                      }}
                      title={`${field.key} (${field.bytes} B)`}
                      className={`flex cursor-pointer items-center justify-center font-mono text-[11px] font-medium text-[#041410] transition-opacity focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-white ${
                        activeFieldIdx !== null && !selected
                          ? "opacity-45 hover:opacity-80"
                          : "opacity-100"
                      }`}
                    >
                      {field.bytes >= 4 ? `${field.bytes}B` : ""}
                    </button>
                  );
                })}
              </div>

              <div
                className="mt-6 divide-y divide-white/[0.07]"
                role="table"
                aria-label="Block header fields"
              >
                <div
                  className="grid grid-cols-12 gap-3 pb-2.5 font-mono text-xs text-[#7F8E9F]"
                  role="row"
                >
                  <span className="col-span-4 sm:col-span-3" role="columnheader">
                    Field
                  </span>
                  <span className="col-span-6 sm:col-span-7" role="columnheader">
                    What it stores
                  </span>
                  <span className="col-span-2 text-right" role="columnheader">
                    Size
                  </span>
                </div>
                {HEADER_FIELDS.map((field, idx) => {
                  const selected = activeFieldIdx === idx;
                  return (
                    <div
                      key={field.key}
                      role="row"
                      onMouseEnter={() => setActiveFieldIdx(idx)}
                      onClick={() => setActiveFieldIdx(idx)}
                      className={`grid cursor-pointer grid-cols-12 items-baseline gap-3 rounded-lg px-2 py-3 transition-colors ${
                        selected ? "bg-white/[0.04]" : "hover:bg-white/[0.02]"
                      }`}
                    >
                      <span
                        className="col-span-4 flex items-center gap-2 font-mono text-[13px] text-[#F4F7FA] sm:col-span-3"
                        role="cell"
                      >
                        <span
                          className="size-2 shrink-0 rounded-full"
                          style={{ backgroundColor: field.tone }}
                        />
                        {field.key}
                      </span>
                      <span
                        className="col-span-6 text-[14.5px] text-[#9BA7B4] sm:col-span-7"
                        role="cell"
                      >
                        {field.desc}
                      </span>
                      <span
                        className="col-span-2 text-right font-mono text-xs text-[#D2DCE6] tabular-nums"
                        role="cell"
                      >
                        {field.bytes} B
                      </span>
                    </div>
                  );
                })}
              </div>
            </div>
          </div>
        </section>

        {/* Section 4: Seven codecs benchmark table */}
        <section
          id="codecs"
          aria-labelledby="codecs-title"
          className="border-t border-white/[0.08] py-20 sm:py-24"
        >
          <div className="mx-auto max-w-[1140px] px-5 sm:px-6">
            <div className="mb-10 grid gap-5 lg:grid-cols-12 lg:items-end">
              <div className="lg:col-span-6">
                <h2
                  id="codecs-title"
                  className="font-display text-3xl font-semibold tracking-[-0.03em] text-[#F4F7FA] sm:text-4xl"
                  style={{ textWrap: "balance" }}
                >
                  Choosing the smallest of seven codecs
                </h2>
              </div>
              <p className="text-[15.5px] leading-relaxed text-[#9BA7B4] lg:col-span-6">
                shrunk evaluates every codec that fits a block and stores the
                smallest output. Steady counters and flat setpoints shrink far
                more than noisy floating-point metrics.
              </p>
            </div>

            <div className="panel overflow-hidden rounded-2xl">
              <div className="overflow-x-auto">
                <table className="w-full border-collapse text-left">
                  <thead>
                    <tr className="border-b border-white/[0.08] bg-white/[0.02] font-mono text-xs text-[#7F8E9F]">
                      <th scope="col" className="px-5 py-3.5 font-medium">
                        Series
                      </th>
                      <th
                        scope="col"
                        className="hidden px-4 py-3.5 font-medium sm:table-cell"
                      >
                        Codec picked
                      </th>
                      <th
                        scope="col"
                        className="hidden px-4 py-3.5 text-right font-medium md:table-cell"
                      >
                        Points
                      </th>
                      <th
                        scope="col"
                        className="px-4 py-3.5 text-right font-medium"
                      >
                        Stored
                      </th>
                      <th
                        scope="col"
                        className="px-5 py-3.5 text-right font-medium"
                      >
                        Ratio
                      </th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-white/[0.07]">
                    {CODEC_ROWS.map((row) => (
                      <tr
                        key={row.series}
                        className="transition-colors hover:bg-white/[0.02]"
                      >
                        <td className="px-5 py-4 font-mono text-sm text-[#F4F7FA]">
                          {row.series}
                        </td>
                        <td className="hidden px-4 py-4 font-mono text-xs text-[#9BA7B4] sm:table-cell">
                          {row.codec}
                        </td>
                        <td className="hidden px-4 py-4 text-right font-mono text-xs text-[#9BA7B4] tabular-nums md:table-cell">
                          {row.points}
                        </td>
                        <td className="px-4 py-4 text-right font-mono text-sm text-[#D6E0EA] tabular-nums">
                          {row.stored}
                        </td>
                        <td className="px-5 py-4 text-right font-mono text-sm font-medium text-[#3EE6B5] tabular-nums">
                          {row.ratio}
                        </td>
                      </tr>
                    ))}
                    <tr className="bg-[#3EE6B5]/[0.05]">
                      <td className="px-5 py-4 text-sm font-semibold text-white">
                        Total (9.2 MiB raw)
                      </td>
                      <td className="hidden px-4 py-4 text-xs text-[#9BA7B4] sm:table-cell">
                        Best codec per block
                      </td>
                      <td className="hidden px-4 py-4 text-right font-mono text-xs text-[#D6E0EA] tabular-nums md:table-cell">
                        600,000
                      </td>
                      <td className="px-4 py-4 text-right font-mono text-sm font-semibold text-white tabular-nums">
                        1.4 MiB
                      </td>
                      <td className="px-5 py-4 text-right font-mono text-sm font-semibold text-[#3EE6B5] tabular-nums">
                        6.5x
                      </td>
                    </tr>
                  </tbody>
                </table>
              </div>
            </div>
            <p className="mt-4 text-[13.5px] text-[#7F8E9F]">
              Measured on generated data with a release build of{" "}
              <code className="font-mono text-[#D2DCE6]">shrunk demo</code>.
            </p>
          </div>
        </section>

        {/* Section 5: Build and run with Rare UI GooeyNav + CodeBlock */}
        <section
          id="build"
          aria-labelledby="build-title"
          className="border-t border-white/[0.08] py-20 sm:py-24"
        >
          <div className="mx-auto grid max-w-[1140px] gap-10 px-5 sm:px-6 lg:grid-cols-12 lg:items-start">
            <div className="lg:col-span-5">
              <h2
                id="build-title"
                className="font-display text-3xl font-semibold tracking-[-0.03em] text-[#F4F7FA] sm:text-4xl"
                style={{ textWrap: "balance" }}
              >
                Build and run in seconds
              </h2>
              <p className="mt-4 text-[15.5px] leading-relaxed text-[#9BA7B4]">
                shrunk compiles to a single Rust library and command-line binary
                with no external runtime dependencies. Run the built-in demo to
                reproduce every number on this page.
              </p>

              <div className="mt-7 flex flex-wrap gap-x-6 gap-y-2.5 text-sm">
                <a
                  href="https://github.com/shrunk-db/shrunk/blob/main/docs/Install.md"
                  target="_blank"
                  rel="noopener noreferrer"
                  className="inline-flex items-center gap-1 text-[#D6E0EA] underline decoration-white/25 underline-offset-4 transition-colors hover:text-[#3EE6B5] hover:decoration-[#3EE6B5]"
                >
                  Install guide
                  <ArrowUpRight className="size-3.5" aria-hidden="true" />
                </a>
                <a
                  href="https://github.com/shrunk-db/shrunk/blob/main/docs/Architecture.md"
                  target="_blank"
                  rel="noopener noreferrer"
                  className="inline-flex items-center gap-1 text-[#D6E0EA] underline decoration-white/25 underline-offset-4 transition-colors hover:text-[#3EE6B5] hover:decoration-[#3EE6B5]"
                >
                  Architecture
                  <ArrowUpRight className="size-3.5" aria-hidden="true" />
                </a>
                <a
                  href="https://github.com/shrunk-db/shrunk"
                  target="_blank"
                  rel="noopener noreferrer"
                  className="inline-flex items-center gap-1 text-[#D6E0EA] underline decoration-white/25 underline-offset-4 transition-colors hover:text-[#3EE6B5] hover:decoration-[#3EE6B5]"
                >
                  Source on GitHub
                  <ArrowUpRight className="size-3.5" aria-hidden="true" />
                </a>
              </div>
            </div>

            <div className="space-y-3.5 lg:col-span-7">
              <GooeyNav
                aria-label="Quick start examples"
                size="sm"
                items={CODE_TABS.map((t) => t.label)}
                value={codeTabIdx}
                onChange={setCodeTabIdx}
                activeColor="#3EE6B5"
                activeLabelColor="#041410"
              />

              <CodeBlock
                code={activeCode.code}
                language={activeCode.language}
                filename={activeCode.filename}
                accent="#3EE6B5"
                mode="dark"
                highlightLines={[...activeCode.highlightLines]}
              />
            </div>
          </div>
        </section>

        {/* Section 6: Interactive FAQ powered by Rare UI Faq */}
        <section
          id="faq"
          aria-labelledby="faq-title"
          className="border-t border-white/[0.08] py-20 pb-28 sm:py-24 sm:pb-32"
        >
          <div className="mx-auto grid max-w-[1140px] gap-10 px-5 sm:px-6 lg:grid-cols-12 lg:items-start">
            <div className="lg:col-span-5">
              <h2
                id="faq-title"
                className="font-display text-3xl font-semibold tracking-[-0.03em] text-[#F4F7FA] sm:text-4xl"
                style={{ textWrap: "balance" }}
              >
                Common questions
              </h2>
              <p className="mt-4 text-[15.5px] leading-relaxed text-[#9BA7B4]">
                Click any question to read how the storage layout, crash
                recovery, and query engine behave under real workloads.
              </p>
            </div>

            <div className="lg:col-span-7">
              <Faq
                items={FAQ_ITEMS}
                defaultValue="why-1024"
                accent="#3EE6B5"
                avatar={<img src="/logo.svg" alt="" width={20} height={20} />}
              />
            </div>
          </div>
        </section>
      </main>

      <footer className="border-t border-white/[0.08] bg-[#05070A] py-10 pb-24 text-sm text-[#7F8E9F]">
        <div className="mx-auto flex max-w-[1140px] flex-wrap items-center justify-between gap-4 px-5 sm:px-6">
          <div className="flex items-center gap-2.5">
            <img src="/logo.svg" alt="" width={20} height={20} />
            <span>shrunk is released under GPL-3.0.</span>
          </div>
          <nav aria-label="Footer" className="flex items-center gap-6">
            <a
              href="https://github.com/shrunk-db/shrunk"
              target="_blank"
              rel="noopener noreferrer"
              className="text-[#A5B4C3] transition-colors hover:text-white"
            >
              GitHub
            </a>
            <a
              href="https://github.com/shrunk-db/shrunk/tree/main/docs"
              target="_blank"
              rel="noopener noreferrer"
              className="text-[#A5B4C3] transition-colors hover:text-white"
            >
              Docs
            </a>
            <a
              href="https://github.com/shrunk-db/shrunk/blob/main/LICENSE"
              target="_blank"
              rel="noopener noreferrer"
              className="text-[#A5B4C3] transition-colors hover:text-white"
            >
              License
            </a>
          </nav>
        </div>
      </footer>

      {/* Rare UI ScrollProgress floating navigator */}
      <ScrollProgress
        sections={NAV_SECTIONS.map(({ id, label }) => ({ id, label }))}
        className="hidden sm:block"
      />
    </div>
  );
}
