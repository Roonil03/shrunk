import { useState } from "react";
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { StepPlayer } from "@/components/ui/step-player";
import { AnimatedCounter } from "@/components/ui/animated-counter";

const STEPS = [
  {
    id: "buffer",
    label: "Buffer 1,024 readings",
    title: "Buffer 1,024 readings into an active block",
    body: "Incoming timestamp-value pairs append to a crash-safe write-ahead log (WAL) and fill an in-memory block of 1,024 readings (16,384 raw bytes).",
    metricLabel: "Buffered readings",
    metricValue: 1024,
    metricSuffix: " pts",
    subMetric: "16,384 raw bytes before compression",
  },
  {
    id: "codecs",
    label: "Race seven codecs",
    title: "Test applicable codecs and keep the smallest output",
    body: "When a block reaches 1,024 readings, shrunk tries each codec that fits the signal: Delta, RLE, Gorilla, Gorilla-RLE, Predictor, or Raw fallback.",
    metricLabel: "Winning payload",
    metricValue: 2418,
    metricSuffix: " B",
    subMetric: "6.77x smaller than 16,384 raw bytes",
  },
  {
    id: "header",
    label: "Seal 58-byte header",
    title: "Seal the immutable block beside a 58-byte header",
    body: "shrunk writes min/max timestamps, min/max values, reading count, finite sum, codec ID, and two CRC-32 checksums into a fixed 58-byte header.",
    metricLabel: "Header overhead",
    metricValue: 58,
    metricSuffix: " B",
    subMetric: "0.45 bits per reading, checksums included",
  },
  {
    id: "prune",
    label: "Skip 194 of 196 blocks",
    title: "Prune blocks from headers before decompressing",
    body: "A 300-second query binary-searches block headers and decodes only the 2 overlapping blocks. Full-series averages decode 0 blocks by reading header sums and counts.",
    metricLabel: "Blocks skipped",
    metricValue: 194,
    metricSuffix: " / 196",
    subMetric: "Only 2 blocks decoded for a 300s window",
  },
] as const;

const CODEC_RACE = [
  { name: "raw", bytes: 16384, pct: 100, winner: false },
  { name: "delta", bytes: 6420, pct: 39.2, winner: false },
  { name: "gorilla", bytes: 3112, pct: 19.0, winner: false },
  { name: "gorilla-rle", bytes: 2418, pct: 14.8, winner: true },
];

const BLOCKS = Array.from({ length: 196 }, (_, i) => i);

export function BlockWalkthrough() {
  const [step, setStep] = useState(3);
  const [playing, setPlaying] = useState(false);
  const [queryMode, setQueryMode] = useState<"window" | "avg">("window");
  const reduced = useReducedMotion();

  const current = STEPS[step];

  return (
    <section
      id="pipeline"
      aria-labelledby="pipeline-title"
      className="border-t border-white/[0.08] py-20 sm:py-24"
    >
      <div className="mx-auto max-w-[1140px] px-5 sm:px-6">
        <div className="mb-10 flex flex-col gap-6 lg:flex-row lg:items-end lg:justify-between">
          <div className="max-w-xl">
            <h2
              id="pipeline-title"
              className="font-display text-3xl font-semibold tracking-[-0.03em] text-[#F4F7FA] sm:text-4xl"
              style={{ textWrap: "balance" }}
            >
              How shrunk seals and skips blocks
            </h2>
            <p className="mt-3 text-[15.5px] leading-relaxed text-[#9BA7B4]">
              Step through the write and query path using the player below, or
              click any stage to inspect what stays on disk.
            </p>
          </div>

          <StepPlayer
            steps={STEPS.map((s) => ({ label: s.label, duration: 4200 }))}
            value={step}
            onValueChange={setStep}
            playing={playing}
            onPlayingChange={setPlaying}
            loop
            seekable
            size={44}
            controlPosition="left"
          />
        </div>

        <div className="grid gap-6 lg:grid-cols-12">
          {/* Left: Step rail + active narrative */}
          <div className="flex flex-col gap-3 lg:col-span-5">
            {STEPS.map((item, idx) => {
              const active = idx === step;
              return (
                <button
                  key={item.id}
                  type="button"
                  onClick={() => {
                    setStep(idx);
                    setPlaying(false);
                  }}
                  aria-current={active ? "step" : undefined}
                  className={`group w-full cursor-pointer rounded-xl border px-4 py-3.5 text-left transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#3EE6B5]/60 ${
                    active
                      ? "border-[#3EE6B5]/40 bg-[#101A21]"
                      : "border-white/[0.07] bg-white/[0.015] hover:border-white/15 hover:bg-white/[0.03]"
                  }`}
                >
                  <div className="flex items-center gap-3">
                    <span
                      className={`font-mono text-xs tabular-nums ${
                        active ? "text-[#3EE6B5]" : "text-[#6D7B8A]"
                      }`}
                    >
                      0{idx + 1}
                    </span>
                    <span
                      className={`text-[15px] font-medium ${
                        active ? "text-[#F4F7FA]" : "text-[#A7B4C2]"
                      }`}
                    >
                      {item.label}
                    </span>
                  </div>
                  {active && (
                    <p className="mt-2 pl-7 text-[14px] leading-relaxed text-[#9BA7B4]">
                      {item.body}
                    </p>
                  )}
                </button>
              );
            })}
          </div>

          {/* Right: Live interactive visual stage */}
          <div className="panel flex flex-col justify-between rounded-2xl p-5 sm:p-6 lg:col-span-7">
            <div className="flex flex-col gap-3 border-b border-white/[0.08] pb-4 sm:flex-row sm:items-start sm:justify-between sm:gap-6">
              <div className="min-w-0 flex-1">
                <p className="font-mono text-xs text-[#3EE6B5]">
                  Stage 0{step + 1} of 04
                </p>
                <h3 className="mt-1 font-display text-xl font-semibold tracking-[-0.02em] text-[#F4F7FA]">
                  {current.title}
                </h3>
              </div>
              <div className="shrink-0 sm:text-right">
                <p className="font-mono text-[11px] text-[#7F8E9F]">
                  {current.metricLabel}
                </p>
                <p className="mt-0.5 font-mono text-2xl font-medium text-[#3EE6B5]">
                  <AnimatedCounter
                    value={
                      step === 3 && queryMode === "avg"
                        ? 196
                        : current.metricValue
                    }
                    suffix={current.metricSuffix}
                  />
                </p>
              </div>
            </div>

            <div className="my-6 min-h-[224px] flex flex-col justify-center">
              <AnimatePresence mode="wait" initial={false}>
                {step === 0 && (
                  <motion.div
                    key="stage-buffer"
                    initial={reduced ? { opacity: 0 } : { opacity: 0, y: 8 }}
                    animate={{ opacity: 1, y: 0 }}
                    exit={reduced ? { opacity: 0 } : { opacity: 0, y: -8 }}
                    transition={{ duration: 0.22 }}
                    className="space-y-4"
                  >
                    <div className="flex items-center justify-between font-mono text-xs text-[#8E9BA9]">
                      <span>Active block buffer (1,024 slots)</span>
                      <span className="text-[#3EE6B5]">100% full, ready to seal</span>
                    </div>
                    <div className="grid grid-cols-16 gap-1.5">
                      {Array.from({ length: 64 }, (_, i) => (
                        <span
                          key={i}
                          className="h-3.5 rounded-[3px] bg-[#3EE6B5]/80"
                          style={{ opacity: 0.35 + ((i % 8) / 10) * 0.65 }}
                        />
                      ))}
                    </div>
                    <div className="flex flex-wrap items-center justify-between gap-2 rounded-xl border border-white/[0.08] bg-white/[0.02] px-4 py-3 font-mono text-xs text-[#9BA7B4]">
                      <span>WAL durability: fsync per batch</span>
                      <span className="text-[#EAF1F7]">16 B x 1,024 = 16,384 B raw</span>
                    </div>
                  </motion.div>
                )}

                {step === 1 && (
                  <motion.div
                    key="stage-codecs"
                    initial={reduced ? { opacity: 0 } : { opacity: 0, y: 8 }}
                    animate={{ opacity: 1, y: 0 }}
                    exit={reduced ? { opacity: 0 } : { opacity: 0, y: -8 }}
                    transition={{ duration: 0.22 }}
                    className="space-y-3.5"
                  >
                    {CODEC_RACE.map((codec) => (
                      <div key={codec.name} className="space-y-1.5">
                        <div className="flex items-center justify-between font-mono text-xs">
                          <span
                            className={
                              codec.winner
                                ? "font-medium text-[#3EE6B5]"
                                : "text-[#9BA7B4]"
                            }
                          >
                            {codec.name}
                            {codec.winner ? " (selected)" : ""}
                          </span>
                          <span className="text-[#D2DCE6] tabular-nums">
                            {codec.bytes.toLocaleString("en-US")} B
                          </span>
                        </div>
                        <div className="h-2.5 overflow-hidden rounded-full bg-white/[0.07]">
                          <motion.div
                            initial={{ width: 0 }}
                            animate={{ width: `${codec.pct}%` }}
                            transition={
                              reduced
                                ? { duration: 0 }
                                : { duration: 0.55, ease: [0.22, 1, 0.36, 1] }
                            }
                            className={`h-full rounded-full ${
                              codec.winner ? "bg-[#3EE6B5]" : "bg-white/25"
                            }`}
                          />
                        </div>
                      </div>
                    ))}
                  </motion.div>
                )}

                {step === 2 && (
                  <motion.div
                    key="stage-header"
                    initial={reduced ? { opacity: 0 } : { opacity: 0, y: 8 }}
                    animate={{ opacity: 1, y: 0 }}
                    exit={reduced ? { opacity: 0 } : { opacity: 0, y: -8 }}
                    transition={{ duration: 0.22 }}
                    className="space-y-4"
                  >
                    <div className="grid gap-3 sm:grid-cols-12">
                      <div className="rounded-xl border border-[#3EE6B5]/40 bg-[#3EE6B5]/[0.08] p-4 sm:col-span-5">
                        <p className="font-mono text-xs text-[#3EE6B5]">
                          58-byte block header
                        </p>
                        <dl className="mt-3 space-y-1.5 font-mono text-xs">
                          <div className="flex justify-between">
                            <dt className="text-[#8E9BA9]">t_min..t_max</dt>
                            <dd className="text-[#F4F7FA]">16 B</dd>
                          </div>
                          <div className="flex justify-between">
                            <dt className="text-[#8E9BA9]">v_min..v_max</dt>
                            <dd className="text-[#F4F7FA]">16 B</dd>
                          </div>
                          <div className="flex justify-between">
                            <dt className="text-[#8E9BA9]">count + sum</dt>
                            <dd className="text-[#F4F7FA]">12 B</dd>
                          </div>
                          <div className="flex justify-between">
                            <dt className="text-[#8E9BA9]">codec + len + crc</dt>
                            <dd className="text-[#F4F7FA]">14 B</dd>
                          </div>
                        </dl>
                      </div>
                      <div className="flex flex-col justify-between rounded-xl border border-white/10 bg-white/[0.025] p-4 sm:col-span-7">
                        <div>
                          <p className="font-mono text-xs text-[#9BA7B4]">
                            Immutable compressed payload
                          </p>
                          <p className="mt-2 text-sm text-[#C7D2DE]">
                            Stored right next to its header and checked by its
                            own CRC-32 checksum. Queries never touch these bytes
                            unless the header overlaps.
                          </p>
                        </div>
                        <div className="mt-4 flex items-center justify-between border-t border-white/[0.08] pt-3 font-mono text-xs text-[#8E9BA9]">
                          <span>Payload: 2,418 B</span>
                          <span className="text-[#3EE6B5]">CRC-32 verified</span>
                        </div>
                      </div>
                    </div>
                  </motion.div>
                )}

                {step === 3 && (
                  <motion.div
                    key="stage-prune"
                    initial={reduced ? { opacity: 0 } : { opacity: 0, y: 8 }}
                    animate={{ opacity: 1, y: 0 }}
                    exit={reduced ? { opacity: 0 } : { opacity: 0, y: -8 }}
                    transition={{ duration: 0.22 }}
                    className="space-y-4"
                  >
                    <div className="flex flex-wrap items-center justify-between gap-2">
                      <span className="font-mono text-xs text-[#9BA7B4]">
                        {queryMode === "window"
                          ? "Query: cpu.load over 300s (2 decoded, 194 skipped)"
                          : "Query: avg(cpu.load) over all 200,000 points (0 decoded)"}
                      </span>
                      <div className="inline-flex rounded-lg border border-white/10 bg-[#0A0F14] p-0.5 font-mono text-[11px]">
                        <button
                          type="button"
                          onClick={() => setQueryMode("window")}
                          className={`cursor-pointer rounded-md px-2.5 py-1 transition-colors ${
                            queryMode === "window"
                              ? "bg-[#3EE6B5] font-medium text-[#041410]"
                              : "text-[#8E9BA9] hover:text-white"
                          }`}
                        >
                          300s range
                        </button>
                        <button
                          type="button"
                          onClick={() => setQueryMode("avg")}
                          className={`cursor-pointer rounded-md px-2.5 py-1 transition-colors ${
                            queryMode === "avg"
                              ? "bg-[#3EE6B5] font-medium text-[#041410]"
                              : "text-[#8E9BA9] hover:text-white"
                          }`}
                        >
                          full avg()
                        </button>
                      </div>
                    </div>

                    <div
                      className="grid grid-cols-14 gap-1 sm:grid-cols-28"
                      aria-label="196 sealed blocks map"
                    >
                      {BLOCKS.map((i) => {
                        const decoded =
                          queryMode === "window" && (i === 142 || i === 143);
                        const headerRead = queryMode === "avg";
                        return (
                          <span
                            key={i}
                            className={`h-2.5 rounded-[2px] transition-colors duration-300 ${
                              decoded
                                ? "bg-[#3EE6B5] shadow-[0_0_10px_rgba(62,230,181,0.6)]"
                                : headerRead
                                  ? "bg-[#3EE6B5]/35"
                                  : "bg-white/[0.1]"
                            }`}
                          />
                        );
                      })}
                    </div>

                    <div className="flex flex-wrap gap-x-5 gap-y-1.5 font-mono text-[11px] text-[#8E9BA9]">
                      <span className="inline-flex items-center gap-2">
                        <span className="size-2.5 rounded-[2px] bg-[#3EE6B5]" />
                        {queryMode === "window"
                          ? "2 blocks decoded"
                          : "0 blocks decoded"}
                      </span>
                      <span className="inline-flex items-center gap-2">
                        <span
                          className={`size-2.5 rounded-[2px] ${
                            queryMode === "avg"
                              ? "bg-[#3EE6B5]/35"
                              : "bg-white/[0.12]"
                          }`}
                        />
                        {queryMode === "window"
                          ? "194 blocks skipped via binary search"
                          : "196 headers summed directly"}
                      </span>
                    </div>
                  </motion.div>
                )}
              </AnimatePresence>
            </div>

            <div className="flex flex-wrap items-center justify-between gap-2 border-t border-white/[0.08] pt-3.5 font-mono text-xs text-[#7F8E9F]">
              <span>
                {step === 3 && queryMode === "avg"
                  ? "196 of 196 blocks answered from header sum + count"
                  : current.subMetric}
              </span>
              <span>200,000 points = 196 sealed blocks</span>
            </div>
          </div>
        </div>
      </div>
    </section>
  );
}
