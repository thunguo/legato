import { Animated, Canvas, View, createAnimatedValue, effect, reduceMotion } from "nsh";
import { agentScoreColors } from "./brandPalette";
import { center, dark, theme as t } from "./common";

// The native renderer interpolates a single clock. Pointer movement never changes the score.
function clock(duration: number) {
  const value = createAnimatedValue(0);
  effect(() => {
    if (reduceMotion()) return;
    const loop = Animated.loop(Animated.timing(value, { toValue: 1, duration, easing: "linear", frameRate: 30 }));
    void loop.start();
    return () => loop.stop();
  });
  return value;
}

export function Score(p: { id: string }) {
  const phase = clock(11000);
  const range = Array.from({ length: 17 }, (_, i) => i / 16);
  return <Canvas testID="agent-score" style={{ flex: 1, height: 116 }} draw={(g, { width: w, height: h }) => {
    if (w < 60) return;
    const [lead, tail] = agentScoreColors(p.id, dark());
    const ink = g.createLinearGradient(0, 0, w, 0);
    ink.addColorStop(0, tail + "00");
    ink.addColorStop(.32, lead + "ce");
    ink.addColorStop(.58, lead);
    ink.addColorStop(1, tail + "cc");
    const scale = Math.min(1.06, w / 330 + .12), tau = 2 * Math.PI;
    const wave = (u: number, pitch: number, offset = 0) => phase.interpolate({
      inputRange: range,
      outputRange: range.map(f => {
        const a = tau * f, drift = .013 * Math.sin(a);
        const centerY = 22 * (Math.sin(tau * (1.23 * u + .048 + drift)) - .19 * Math.cos(tau * (1.87 * u + .09))) + 4 * Math.sin(a - u * 4);
        const space = 7.8 + 1.35 * Math.sin(u * 7 + .4 * Math.cos(a));
        return h / 2 + scale * (centerY + pitch * space / 2 + offset);
      })
    });
    g.strokeStyle = ink;
    g.fillStyle = ink;
    g.lineWidth = Math.max(.7, scale * .96);
    g.globalAlpha = .54;
    // Smooth cubic segments share tangents at each join.
    for (let pitch = -4; pitch <= 4; pitch += 2) {
      g.beginPath();
      g.moveTo(0, wave(0, pitch));
      for (let j = 0; j < 10; j++) {
        const u = j / 10;
        g.bezierCurveTo(w * (u + 1 / 30), wave(u + 1 / 30, pitch), w * (u + 2 / 30), wave(u + 2 / 30, pitch), w * (u + .1), wave(u + .1, pitch));
      }
      g.stroke();
    }
    g.globalAlpha = .85;
    const notes = w < 215 ? [[.22, 2], [.49, 0], [.66, -2], [.9, 1]] : [[.19, 1], [.34, -2], [.51, 3], [.61, 1], [.77, -1], [.929, -3]];
    const pair = notes.length - 4;
    const [a, pa] = notes[pair], [b, pb] = notes[pair + 1], [c, pc] = notes[pair + 2];
    const beam = wave(a, pa, -27), end = wave(a, pa, -33);
    const stem = 4.26 * scale;
    g.lineWidth = 1.26 * scale;
    notes.forEach(([u, pitch], index) => {
      const down = pitch < 0 && index !== pair + 1, x = u * w, y = wave(u, pitch);
      const sx = x + (down ? -stem : stem);
      g.beginPath();
      g.moveTo(sx, y);
      g.lineTo(sx, index === pair ? beam : index === pair + 1 ? end : wave(u, pitch, down ? 25 : -25));
      g.stroke();
      g.beginPath();
      g.ellipse(x, y, 5.05 * scale, 3.48 * scale, -.39, 0, tau);
      g.fill();
      if (index === notes.length - 1) {
        g.fillStyle = t().paper;
        g.beginPath();
        g.ellipse(x, y, 3.28 * scale, 1.75 * scale, -.56, 0, tau);
        g.fill();
        g.fillStyle = ink;
      }
    });
    g.beginPath();
    g.moveTo(a * w + stem, beam);
    g.lineTo(b * w + stem, end);
    g.lineTo(b * w + stem, wave(a, pa, -29));
    g.lineTo(a * w + stem, wave(a, pa, -23));
    g.fill();
    const left = w * (a + .22 * (c - a)), right = w * (c - .22 * (c - a));
    g.beginPath();
    g.moveTo(a * w, wave(a, pa, 8));
    g.bezierCurveTo(left, wave(a, pa, 24), right, wave(b, pb, 24), c * w, wave(c, pc, 8));
    g.bezierCurveTo(right, wave(b, pb, 26), left, wave(a, pa, 26), a * w, wave(a, pa, 8));
    g.fill();
  }} />;
}

export function MiniLevels(p?: { color?: string; active?: boolean }) {
  const beat = clock(950);
  return <Canvas style={{ width: 12, height: 14, flexShrink: 0 }} draw={g => {
    g.strokeStyle = p?.color ?? t().primary;
    g.lineWidth = 1.85;
    g.lineCap = "round";
    for (let i = 0; i < 3; i++) {
      const amp = [1.4, 4.4, 2.2, 1.4].map((_, j) => [1.4, 4.4, 2.2][(i + j) % 3]);
      const y = (d: number) => p?.active === false ? 7 + d * 1.6 : beat.interpolate({ inputRange: [0, .33, .66, 1], outputRange: amp.map(x => 7 + d * x) });
      g.beginPath();
      g.moveTo(i * 4 + 2, y(-1));
      g.lineTo(i * 4 + 2, y(1));
      g.stroke();
    }
  }} />;
}

/**
 * Signature Legato musical slur (<Canvas>) connecting two Harness instruments
 * during cross-agent Handoff / Failover transitions (Decision 4A).
 */
export function LegatoSlur(p: { fromId: string; toId: string; width?: number; height?: number }) {
  const w = () => p.width ?? 44;
  const h = () => p.height ?? 16;
  return <Canvas style={{ width: w(), height: h(), flexShrink: 0 }} draw={(g, { width, height }) => {
    const [lead] = agentScoreColors(p.fromId, dark());
    const [tail] = agentScoreColors(p.toId, dark());
    const grad = g.createLinearGradient(0, 0, width, 0);
    grad.addColorStop(0, lead);
    grad.addColorStop(1, tail);
    g.strokeStyle = grad;
    g.fillStyle = grad;
    g.lineWidth = 1.65;
    g.lineCap = "round";
    // Upper musical legato slur arc
    const pad = 4;
    const midY = height * 0.68;
    const peakY = height * 0.16;
    g.beginPath();
    g.moveTo(pad, midY);
    g.bezierCurveTo(width * 0.3, peakY, width * 0.7, peakY, width - pad - 2, midY);
    g.stroke();
    // Subtle directional arrowhead at destination note
    const ex = width - pad;
    g.beginPath();
    g.moveTo(ex - 4.5, midY - 3.5);
    g.lineTo(ex, midY);
    g.lineTo(ex - 4.5, midY + 2.8);
    g.stroke();
    // Tiny origin note head
    g.beginPath();
    g.ellipse(pad, midY, 2.1, 1.5, -0.35, 0, Math.PI * 2);
    g.fill();
  }} />;
}

function Levels() {
  return <MiniLevels />;
}

// Paired notes are reserved for an established connection. Different contours
// keep the other states legible at small sizes, including in monochrome.
export function StatusMark(p: { kind: string }) {
  return <View style={{ ...center, width: 18, height: 18 }}>
    <If when={p.kind === "checking"} else={
      <Canvas style={{ width: 18, height: 18 }} draw={g => {
        const kind = p.kind;
        const color = kind === "ready" ? t().success : kind === "found" ? t().primary :
          ["missing", "client"].includes(kind) ? t().muted : t().warning;
        g.fillStyle = color;
        g.strokeStyle = color;
        g.lineWidth = 1.55;
        g.lineCap = "round";
        g.lineJoin = "round";
        const line = (x: number, y: number, u: number, v: number) => {
          g.beginPath();
          g.moveTo(x, y);
          g.lineTo(u, v);
          g.stroke();
        };
        const head = (x: number, y: number) => {
          g.beginPath();
          g.ellipse(x, y, 3.15, 2.35, -.4, 0, Math.PI * 2);
          g.fill();
        };
        if (kind === "ready") {
          head(4.2, 14);
          head(13, 12);
          line(6.6, 13.4, 6.6, 4.4);
          line(15.4, 11.4, 15.4, 2.5);
          g.lineWidth = 2.5;
          line(7, 4.5, 15, 2.8);
        } else if (kind === "found") {
          head(6.5, 13.6);
          line(8.9, 13, 8.9, 2);
          g.beginPath();
          g.moveTo(8.9, 2);
          g.bezierCurveTo(9.5, 5.4, 15.9, 5.9, 13, 10);
          g.bezierCurveTo(13.2, 7.7, 10.7, 7.5, 8.9, 6);
          g.fill();
        } else if (kind === "login") {
          g.beginPath();
          g.arc(9, 7.5, 3.65, Math.PI, Math.PI * 2);
          g.stroke();
          g.beginPath();
          g.roundRect(3.6, 7.5, 10.8, 8.4, 2.1);
          g.stroke();
          line(9, 10.8, 9, 12.8);
        } else if (kind === "missing" || kind === "client") {
          head(6.6, 13.4);
          line(9, 13, 9, 11.5);
          line(9, 6.7, 9, 3.6);
          line(9, 3.6, 14.2, 2.6);
          line(2.5, 2.5, 15.5, 15.5);
        } else if (kind === "limited") {
          g.beginPath();
          g.arc(9, 9, 6.5, 0, Math.PI * 2);
          g.stroke();
          line(9, 5.2, 9, 9);
          line(9, 9, 12, 10.8);
        } else {
          g.lineWidth = 2.7;
          line(6, 4, 6, 14);
          line(12, 4, 12, 14);
        }
      }} />
    }><Levels /></If>
  </View>;
}
