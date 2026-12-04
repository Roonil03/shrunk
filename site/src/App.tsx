import { useEffect, useRef, useState } from "react";
import { SpotlightNavbar, type NavItem } from "@/components/ui/spotlight-navbar";
import StaggerText from "@/components/ui/stagger-text";
import StatsCounter from "@/components/ui/stats-counter";
import { CopyButton } from "@/components/ui/copy-button";
import LiveDemo from "@/components/live-demo";

const NAV = [
  { id: "live", label: "Live", href: "#live" },
  { id: "label", label: "Headers", href: "#label" },
  { id: "queries", label: "Queries", href: "#queries" },
  { id: "codecs", label: "Codecs", href: "#codecs" },
  { id: "build", label: "Build", href: "#build" },
];

const NAV_ITEMS: NavItem[] = [
  ...NAV.map(({ label, href }) => ({ label, href })),
  { label: "GitHub", href: "https://github.com/shrunk-db/shrunk", external: true },
];

const TERMINAL = `git clone https://github.com/shrunk-db/shrunk.git
cd shrunk
cargo build --release
./target/release/shrunk demo`;

export default function App() {
  const [active, setActive] = useState(0);
  const [scrolled, setScrolled] = useState(false);
  const [sunPlaying, setSunPlaying] = useState(false);
  const sunRef = useRef<HTMLVideoElement>(null);

  useEffect(() => {
    const sun = sunRef.current;
    if (sun) {
      sun.muted = true;
      void sun.play().catch(() => {});
    }
  }, []);

  useEffect(() => {
    const ids = NAV.map((item) => item.id);
    const update = () => {
      setScrolled(window.scrollY > 40);
      let next = 0;
      for (let i = 0; i < ids.length; i++) {
        const el = document.getElementById(ids[i]);
        if (el && el.getBoundingClientRect().top <= 96) next = i;
      }
      const atBottom =
        window.innerHeight + window.scrollY >= document.documentElement.scrollHeight - 4;
      if (atBottom) next = ids.length - 1;
      setActive(next);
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

  return (
    <>
      <header className={scrolled ? "site-head is-scrolled" : "site-head"}>
        <div className="wrap head-inner">
          <a className="brand" href="/" aria-label="shrunk home">
            <img src="/logo.svg" alt="" width={26} height={26} />
            <span>shrunk</span>
          </a>
          <SpotlightNavbar items={NAV_ITEMS} activeIndex={active} className="nav-spotlight" />
        </div>
      </header>

      <main>
        <section className="hero">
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
            <source src="/solar-131-av1.mp4" type='video/mp4; codecs="av01.0.08M.08"' />
            <source src="/solar-131-hevc.mp4" type='video/mp4; codecs="hvc1"' />
            <source src="/solar-131-h264.mp4" type="video/mp4" />
          </video>
          <div className="hero-scrim" aria-hidden="true" />
          <div className="wrap hero-inner">
            <div className="hero-copy">
              <h1>
                <StaggerText delay={40}>Store time-stamped numbers in compressed blocks</StaggerText>
              </h1>
              <p className="lede">
                shrunk is a local Rust database for time series (numbers recorded with
                timestamps). It packs readings into blocks of 1,024, tests applicable
                codecs (compression methods) to keep the smallest output, and writes a
                58-byte header beside each block. When you query a series, shrunk checks
                those headers first so most blocks stay compressed.
              </p>
              <div className="actions">
                <a className="btn btn-primary" href="https://github.com/shrunk-db/shrunk">
                  View source on GitHub
                  <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                    <path
                      d="M3 8h9M8.5 3.5 13 8l-4.5 4.5"
                      stroke="currentColor"
                      strokeWidth="1.75"
                      strokeLinecap="round"
                      strokeLinejoin="round"
                    />
                  </svg>
                </a>
                <a className="btn btn-ghost" href="#live">See live NOAA feed ↓</a>
              </div>
            </div>

            <div className="hero-aside">
              <aside className="blockcard" aria-label="Example sealed block header">
                <div className="blockcard-head">
                  <span className="name">series/temperature, block 42</span>
                  <span className="seal"><i aria-hidden="true" />Sealed</span>
                </div>
                <dl className="fields">
                  <div><dt>t_min</dt><dd>14:00:00</dd></div>
                  <div><dt>t_max</dt><dd>16:49:10</dd></div>
                  <div><dt>count</dt><dd>1,024</dd></div>
                  <div><dt>v_min</dt><dd>18.2</dd></div>
                  <div><dt>v_max</dt><dd>24.9</dd></div>
                  <div><dt>sum</dt><dd>22,431.7</dd></div>
                  <div><dt>has_nan</dt><dd>false</dd></div>
                </dl>
                <div className="blockcard-foot">
                  <span>Codec: <code>gorilla-rle</code></span>
                  <span>Data stays compressed</span>
                </div>
              </aside>

              <div className="ruler" aria-label="File size comparison from shrunk demo">
                <div className="ruler-row">
                  <div className="ruler-label"><span>Raw data</span><b>9.2 MiB</b></div>
                  <div className="track raw"><span style={{ width: "100%" }} /></div>
                </div>
                <div className="ruler-row">
                  <div className="ruler-label"><span>Stored by shrunk</span><b>1.4 MiB</b></div>
                  <div className="track stored"><span style={{ width: "15.2%" }} /></div>
                </div>
                <p className="ruler-note">
                  600,000 generated readings across three series from <code>shrunk demo</code>.
                </p>
              </div>
            </div>
          </div>
          <div className="hero-bar">
            <div className="wrap hero-bar-inner">
              <ul className="facts">
                <li>
                  <StatsCounter value={6.5} decimals={1} suffix="x" className="fact-num" /> smaller file
                </li>
                <li>
                  <StatsCounter value={2} suffix=" of 196" className="fact-num" /> blocks unpacked
                </li>
                <li>
                  <StatsCounter value={58} suffix="-byte" className="fact-num" /> block header
                </li>
              </ul>
              <span className="hero-credit">
                NASA / SDO AIA 131 Å, extreme UV{" "}
                <button type="button" className="sun-control" onClick={() => {
                  const sun = sunRef.current;
                  if (!sun) return;
                  if (sun.paused) void sun.play().catch(() => {});
                  else sun.pause();
                }}>{sunPlaying ? "Pause video" : "Play video"}</button>
              </span>
            </div>
          </div>
        </section>

        <LiveDemo />

        <section className="sheet" id="label">
          <div className="wrap">
            <div className="sheet-head">
              <div>
                <h2>What goes into a 58-byte header</h2>
              </div>
              <p>
                After 1,024 readings, shrunk seals the block and writes a 58-byte header
                next to the compressed data. Sealed blocks never change, so shrunk reads
                these stored fields directly instead of unpacking the block.
              </p>
            </div>

            <div className="spectable" role="table" aria-label="Block header fields">
              <div className="row head" role="row">
                <span role="columnheader">Field</span>
                <span className="col-meaning" role="columnheader">What it stores</span>
                <span className="bytes" role="columnheader">Size</span>
              </div>
              <div className="row" role="row">
                <span className="key" role="cell">t_min, t_max</span>
                <span className="desc" role="cell">First and last timestamp</span>
                <span className="bytes" role="cell">16 B</span>
              </div>
              <div className="row" role="row">
                <span className="key" role="cell">v_min, v_max</span>
                <span className="desc" role="cell">
                  Lowest and highest value, ignored if NaN (missing or invalid numbers) is present
                </span>
                <span className="bytes" role="cell">16 B</span>
              </div>
              <div className="row" role="row">
                <span className="key" role="cell">count</span>
                <span className="desc" role="cell">Number of readings</span>
                <span className="bytes" role="cell">4 B</span>
              </div>
              <div className="row" role="row">
                <span className="key" role="cell">sum</span>
                <span className="desc" role="cell">Sum of all finite values</span>
                <span className="bytes" role="cell">8 B</span>
              </div>
              <div className="row" role="row">
                <span className="key" role="cell">codec, flags</span>
                <span className="desc" role="cell">Codec ID, sum flag, and NaN flag</span>
                <span className="bytes" role="cell">2 B</span>
              </div>
              <div className="row" role="row">
                <span className="key" role="cell">payload_len</span>
                <span className="desc" role="cell">Byte size of the compressed data</span>
                <span className="bytes" role="cell">4 B</span>
              </div>
              <div className="row" role="row">
                <span className="key" role="cell">crc32 x 2</span>
                <span className="desc" role="cell">
                  Two CRC-32 checksums (codes that catch corruption) for header and data
                </span>
                <span className="bytes" role="cell">8 B</span>
              </div>
            </div>

            <p className="callout">
              <code>58 bytes</code> per block with checksums included. Across 1,024 readings,
              that comes to about <code>0.45 bits</code> per reading.
            </p>
          </div>
        </section>

        <section className="sheet" id="queries">
          <div className="wrap">
            <div className="sheet-head">
              <div>
                <h2>How queries skip blocks</h2>
              </div>
              <p>
                shrunk reads block headers in order and unpacks only the blocks that can
                match. Full-block totals come straight from the headers.
              </p>
            </div>

            <div className="split">
              <div className="qcard">
                <p className="q">avg(cpu.load) over all points</p>
                <h3>Answer from sums and counts</h3>
                <p>
                  Because each header stores a sum and count, shrunk computes the full
                  average without unpacking any block.
                </p>
                <div className="answer"><b>196 of 196</b> blocks answered from headers</div>
              </div>
              <div className="qcard">
                <p className="q">cpu.load over 300 seconds</p>
                <h3>Skip blocks outside the time range</h3>
                <p>
                  shrunk uses binary search (halving the list each step) to find the first
                  overlapping block, and skips every block outside the window.
                </p>
                <div className="answer"><b>2 unpacked, 194 skipped</b> out of 196 blocks</div>
              </div>
            </div>
          </div>
        </section>

        <section className="sheet" id="codecs">
          <div className="wrap">
            <div className="sheet-head">
              <div>
                <h2>Choosing the smallest of seven codecs</h2>
              </div>
              <p>
                shrunk tests every codec that fits a block and saves the smallest result.
                Steady counters and flat values shrink far more than noisy decimals.
              </p>
            </div>

            <div className="table-wrap">
              <table className="codec-table">
                <thead>
                  <tr>
                    <th scope="col">Series</th>
                    <th scope="col" className="col-codec">Codec picked</th>
                    <th scope="col" className="num col-points">Points</th>
                    <th scope="col" className="num">Stored</th>
                    <th scope="col" className="num">Ratio</th>
                  </tr>
                </thead>
                <tbody>
                  <tr>
                    <td className="series">cpu.load</td>
                    <td className="codec col-codec">gorilla-rle, predictor</td>
                    <td className="num col-points">200,000</td>
                    <td className="num">1.3 MiB</td>
                    <td className="num">2.3x</td>
                  </tr>
                  <tr>
                    <td className="series">requests.total</td>
                    <td className="codec col-codec">predictor</td>
                    <td className="num col-points">200,000</td>
                    <td className="num">64.2 KiB</td>
                    <td className="num">48.7x</td>
                  </tr>
                  <tr>
                    <td className="series">thermostat.setpoint</td>
                    <td className="codec col-codec">rle</td>
                    <td className="num col-points">200,000</td>
                    <td className="num">14.7 KiB</td>
                    <td className="num">212.0x</td>
                  </tr>
                  <tr className="total">
                    <td>Total</td>
                    <td className="codec col-codec">All codecs</td>
                    <td className="num col-points">600,000</td>
                    <td className="num">1.4 MiB</td>
                    <td className="num">6.5x</td>
                  </tr>
                </tbody>
              </table>
            </div>
            <p className="note">
              Measured on generated data with a release build of <code>shrunk demo</code>.
            </p>
          </div>
        </section>

        <section className="sheet" id="build">
          <div className="wrap build">
            <div>
              <h2>Build and run</h2>
              <p className="build-copy">
                shrunk compiles to a single Rust library and command-line binary with no
                separate server or external runtime dependencies. Run the built-in demo to
                reproduce the numbers above. Licensed under GPL-3.0.
              </p>
              <div className="links">
                <a href="https://github.com/shrunk-db/shrunk/blob/main/docs/Install.md">Install guide</a>
                <a href="https://github.com/shrunk-db/shrunk/blob/main/docs/Architecture.md">Architecture</a>
                <a href="https://github.com/shrunk-db/shrunk">Source on GitHub</a>
              </div>
            </div>

            <div className="terminal" aria-label="Build commands">
              <div className="terminal-head">
                <span className="sh">Shell</span>
                <CopyButton code={TERMINAL} />
              </div>
              <pre>
                <span className="t-p">$</span> <span className="t-cmd">git</span> <span className="t-sub">clone</span> <span className="t-url">https://github.com/shrunk-db/shrunk.git</span>{"\n"}
                <span className="t-p">$</span> <span className="t-cmd">cd</span> shrunk{"\n"}
                <span className="t-p">$</span> <span className="t-cmd">cargo</span> <span className="t-sub">build</span> <span className="t-flag">--release</span>{"\n"}
                <span className="t-p">$</span> <span className="t-cmd">./target/release/shrunk</span> <span className="t-sub">demo</span>{"\n"}
                <span className="t-out"><span className="t-sub">seeded</span> <span className="t-num">3</span> series x <span className="t-num">200000</span> points in <span className="t-num">76 ms</span>; file <span className="t-num">1.4 MiB</span></span>{"\n"}
                <span className="t-out">...</span>{"\n"}
                <span className="t-out"><span className="t-key">blocks:</span> <span className="t-num">196</span> total, <span className="t-num">2</span> visited, <span className="t-num">2</span> decoded, <span className="t-num">194</span> skipped</span>
              </pre>
            </div>
          </div>
        </section>
      </main>

      <footer>
        <div className="wrap">
          <span>shrunk is released under GPL-3.0.</span>
          <nav aria-label="Footer">
            <a href="https://github.com/shrunk-db/shrunk">GitHub</a>
            <a href="https://github.com/shrunk-db/shrunk/tree/main/docs">Docs</a>
            <a href="https://github.com/shrunk-db/shrunk/blob/main/LICENSE">License</a>
          </nav>
        </div>
      </footer>
    </>
  );
}
