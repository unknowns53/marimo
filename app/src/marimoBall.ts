/**
 * 統計の欄に置く、コルクで栓をしたガラス瓶の中の毬藻。累計の作業時間で大きくなる。
 * 体積が時間に比例するよう半径を時間の立方根で伸ばし、FULL_HOURS で水面の下いっぱいになる。
 * 対数で伸ばすと、毎日 10 時間ほど動かす人では数か月で育ちきってしまう。
 * 座標は viewBox の 100 × 130 で、表示の大きさは settings.css が決める。
 */
const MIN_R = 6;
const MAX_R = 30;
const FULL_HOURS = 10_000;
const WATER_Y = 50;
const FLOOR_Y = 115;

export function marimoRadius(hours: number): number {
  return MIN_R + (MAX_R - MIN_R) * Math.cbrt(Math.min(1, Math.max(0, hours) / FULL_HOURS));
}

/** 小石や毛の並びを描くたびに変えないよう、種を固定した乱数で決める。 */
function rng(seed: number): () => number {
  let a = seed;
  return () => {
    a = (a + 0x6d2b79f5) | 0;
    let x = Math.imul(a ^ (a >>> 15), 1 | a);
    x = (x + Math.imul(x ^ (x >>> 7), 61 | x)) ^ x;
    return ((x ^ (x >>> 14)) >>> 0) / 4294967296;
  };
}

const f = (n: number) => n.toFixed(2);

const OUTER =
  "M31 21 L31 29 C31 37 9 37 9 49 L9 115 Q9 127 21 127 L79 127 Q91 127 91 115 L91 49 C91 37 69 37 69 29 L69 21";
const INNER =
  "M33 21 L33 29 C33 39 11 39 11 50 L11 112 Q11 121 20 121 L80 121 Q89 121 89 112 L89 50 C89 39 67 39 67 29 L67 21 Z";

function cork(rand: () => number): string {
  const pores: string[] = [];
  for (let i = 0; i < 26; i++) {
    const x = 33 + rand() * 34;
    const y = 8 + rand() * 18;
    pores.push(`<circle cx="${f(x)}" cy="${f(y)}" r="${f(0.25 + rand() * 0.45)}"/>`);
  }
  return `<path d="M30 8 Q30 5 33 5 L67 5 Q70 5 70 8 L67.5 27 L32.5 27 Z" fill="url(#mb-cork)"/>
  <g fill="#6f4a27" opacity="0.45">${pores.join("")}</g>
  <ellipse cx="50" cy="6" rx="18.5" ry="2" fill="#dcb486"/>`;
}

function gravel(rand: () => number): string {
  const colors = ["#e4ddd0", "#cfc4b1", "#b9ac97", "#a39683", "#d8d2c6", "#8f8574"];
  const stones: string[] = [];
  for (let row = 0; row < 3; row++) {
    for (let x = 8 + rand() * 4; x < 94; x += 5 + rand() * 4) {
      const rx = 2.4 + rand() * 2.6;
      const ry = rx * (0.55 + rand() * 0.2);
      const y = FLOOR_Y + 1.5 + row * 2.6 + rand() * 1.5;
      const c = colors[Math.floor(rand() * colors.length)];
      stones.push(
        `<ellipse cx="${f(x)}" cy="${f(y)}" rx="${f(rx)}" ry="${f(ry)}" fill="${c}"/>` +
          `<ellipse cx="${f(x - rx * 0.3)}" cy="${f(y - ry * 0.4)}" rx="${f(rx * 0.35)}" ry="${f(ry * 0.25)}" fill="#fff" opacity="0.35"/>`,
      );
    }
  }
  return `<rect x="0" y="${FLOOR_Y}" width="100" height="10" fill="url(#mb-sand)"/>${stones.join("")}`;
}

function marimo(r: number, rand: () => number): string {
  const cx = 50;
  const cy = FLOOR_Y + 1 - r * 0.94;
  // 縁から短い毛を出す。長いとウニに、少ないと坊主頭に見える。
  const hairs: string[] = [];
  const count = Math.round(r * 26);
  const tips = ["#33642a", "#437b35", "#558f41", "#69a34e"];
  for (let i = 0; i < count; i++) {
    const a = rand() * Math.PI * 2;
    const from = r * (0.86 + rand() * 0.1);
    const to = r + 0.3 + rand() * (0.4 + r * 0.03);
    const bend = (rand() - 0.5) * 0.5;
    // 上側の毛ほど光を受けて明るい。
    const lit = Math.max(0, -Math.sin(a) * 0.8 - Math.cos(a) * 0.3);
    const c = tips[Math.min(tips.length - 1, Math.floor(lit * 3 + rand() * 1.6))];
    hairs.push(
      `<line x1="${f(cx + Math.cos(a) * from)}" y1="${f(cy + Math.sin(a) * from)}" x2="${f(cx + Math.cos(a + bend / to) * to)}" y2="${f(cy + Math.sin(a + bend / to) * to)}" stroke="${c}"/>`,
    );
  }
  // 光合成でできた酸素の泡が、上側の表面に付く。
  const stuck = [-2.2, -1.5, -0.9]
    .slice(0, r < 10 ? 1 : r < 18 ? 2 : 3)
    .map((a, i) => {
      const br = 0.8 + i * 0.25 + r * 0.02;
      const x = cx + Math.cos(a) * (r + br * 0.4);
      const y = cy + Math.sin(a) * (r + br * 0.4);
      return bubble(x, y, br);
    });
  const rise = [
    { dx: -r * 0.3, dur: 7, delay: 0 },
    { dx: r * 0.25, dur: 9, delay: 3.5 },
    { dx: 0.05 * r, dur: 11, delay: 6.5 },
  ].map(({ dx, dur, delay }, i) => {
    const x = cx + dx;
    const y = cy - r - 1.5;
    const style = `--rise:${f(WATER_Y + 2 - y)}px;--sway:${i % 2 ? 1.5 : -1.5}px;animation-duration:${dur}s;animation-delay:${delay}s`;
    return `<g class="rise" style="${style}">${bubble(x, y, 0.7 + i * 0.2)}</g>`;
  });
  return `<ellipse cx="${cx}" cy="${f(FLOOR_Y + 1.5)}" rx="${f(r * 0.85)}" ry="${f(1.2 + r * 0.1)}" fill="#1d2a18" opacity="0.4" filter="url(#mb-blur)"/>
  <g filter="url(#mb-fuzz)">
    <g stroke-width="0.45" stroke-linecap="round">${hairs.join("")}</g>
    <circle cx="${cx}" cy="${f(cy)}" r="${f(r * 0.95)}" fill="url(#mb-body)"/>
    <circle cx="${cx}" cy="${f(cy)}" r="${f(r * 0.95)}" filter="url(#mb-velvet)"/>
    <circle cx="${cx}" cy="${f(cy)}" r="${f(r * 0.96)}" fill="url(#mb-shade)"/>
  </g>
  ${stuck.join("")}
  ${rise.join("")}`;
}

function bubble(x: number, y: number, r: number): string {
  return `<circle cx="${f(x)}" cy="${f(y)}" r="${f(r)}" class="bubble"/><circle cx="${f(x - r * 0.35)}" cy="${f(y - r * 0.35)}" r="${f(r * 0.3)}" fill="#fff" opacity="0.9"/>`;
}

let drawn = 0;

export function marimoSvg(hours: number): string {
  const r = marimoRadius(hours);
  const rand = rng(11);
  // url(#id) は文書の中で最初の同じ id を指すので、描くたびに id を変える。
  const prefix = `mb${++drawn}-`;
  return `<svg viewBox="0 0 100 130" aria-hidden="true">
  <defs>
    <linearGradient id="mb-cork" x1="0" x2="1">
      <stop offset="0" stop-color="#a8784a"/>
      <stop offset="0.35" stop-color="#cfa274"/>
      <stop offset="1" stop-color="#94673d"/>
    </linearGradient>
    <linearGradient id="mb-water" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" class="water-top"/>
      <stop offset="1" class="water-bottom"/>
    </linearGradient>
    <linearGradient id="mb-sand" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#cbbd9f"/>
      <stop offset="1" stop-color="#a99a7c"/>
    </linearGradient>
    <linearGradient id="mb-streak" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#fff" stop-opacity="0"/>
      <stop offset="0.25" stop-color="#fff" stop-opacity="0.75"/>
      <stop offset="0.7" stop-color="#fff" stop-opacity="0.5"/>
      <stop offset="1" stop-color="#fff" stop-opacity="0"/>
    </linearGradient>
    <radialGradient id="mb-body" cx="0.38" cy="0.3" r="0.75">
      <stop offset="0" stop-color="#93c66c"/>
      <stop offset="0.45" stop-color="#5a9443"/>
      <stop offset="1" stop-color="#2a5222"/>
    </radialGradient>
    <radialGradient id="mb-shade" cx="0.4" cy="0.32" r="0.8">
      <stop offset="0.55" stop-color="#0d2309" stop-opacity="0"/>
      <stop offset="1" stop-color="#0d2309" stop-opacity="0.45"/>
    </radialGradient>
    <filter id="mb-velvet" x="0" y="0" width="1" height="1">
      <feTurbulence type="fractalNoise" baseFrequency="0.75" numOctaves="2" seed="4"/>
      <feColorMatrix type="matrix" values="0 0 0 0 0.09  0 0 0 0 0.22  0 0 0 0 0.06  2.6 0 0 0 -1.05" result="dark"/>
      <feTurbulence type="fractalNoise" baseFrequency="0.7" numOctaves="2" seed="9"/>
      <feColorMatrix type="matrix" values="0 0 0 0 0.5  0 0 0 0 0.74  0 0 0 0 0.36  2 0 0 0 -1.15" result="light"/>
      <feMerge><feMergeNode in="dark"/><feMergeNode in="light"/></feMerge>
      <feComposite in2="SourceAlpha" operator="in"/>
    </filter>
    <filter id="mb-fuzz" x="-15%" y="-15%" width="130%" height="130%">
      <feTurbulence type="fractalNoise" baseFrequency="1.8" numOctaves="2" seed="3"/>
      <feDisplacementMap in="SourceGraphic" scale="${f(0.9 + r * 0.03)}" xChannelSelector="R" yChannelSelector="G"/>
    </filter>
    <filter id="mb-blur" x="-30%" y="-100%" width="160%" height="300%">
      <feGaussianBlur stdDeviation="1.2"/>
    </filter>
    <clipPath id="mb-inside"><path d="${INNER}"/></clipPath>
  </defs>
  ${cork(rand)}
  <path d="${OUTER} Z" class="glass-body"/>
  <g clip-path="url(#mb-inside)">
    <rect x="0" y="${WATER_Y}" width="100" height="80" fill="url(#mb-water)"/>
    ${gravel(rand)}
    ${marimo(r, rand)}
    <rect x="0" y="${WATER_Y}" width="100" height="80" class="murk"/>
    <ellipse cx="50" cy="${WATER_Y}" rx="40" ry="2.4" class="surface"/>
  </g>
  <path d="${OUTER}" class="glass-edge"/>
  <path d="${INNER}" class="glass-inner"/>
  <rect x="14" y="54" width="3.2" height="50" rx="1.6" fill="url(#mb-streak)"/>
  <rect x="15" y="107" width="2" height="7" rx="1" fill="#fff" opacity="0.45"/>
  <rect x="83.5" y="60" width="1.6" height="38" rx="0.8" fill="url(#mb-streak)" opacity="0.5"/>
  <path d="M14.5 46 C16.5 40.5 25 37.5 30.5 35.5" class="glint"/>
  <path d="M35 22 L35 29" class="glint"/>
  <path d="M15 124.5 Q50 127 85 124.5" class="glint thin"/>
</svg>`.replaceAll("mb-", prefix);
}
