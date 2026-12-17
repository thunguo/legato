import { Text, View, cleanup, computed, createAnimatedValue, reduceMotion, signal, type MouseEvent, type TimingConfig } from "nsh";
import {ring, center, column, dark, Icon, row, text, theme } from "./common";
import { AgentMark, type AgentMarkId } from "./agentMark";

// Positions and diameters are relative to the illustration, independent of installed tools.
const marks = [
  { id: "pi", x: .025, y: .28, size: .083, tilt: -14, depth: .42, opacity: .57 },
  { id: "kimi", x: .127, y: .08, size: .111, tilt: -10, depth: .74, opacity: .85 },
  { id: "deepseek", x: .266, y: -.07, size: .135, tilt: -7, depth: .93 },
  { id: "codex", x: .447, y: -.175, size: .183, tilt: -3, depth: 1.16 },
  { id: "claude", x: .647, y: -.19, size: .163, tilt: 9, depth: 1.12 },
  { id: "antigravity", x: .811, y: -.08, size: .126, tilt: 10, depth: .90 },
  { id: "opencode", x: .906, y: .16, size: .091, tilt: 14, depth: .55, opacity: .67 },
] satisfies { id: AgentMarkId; x: number; y: number; size: number; tilt: number; depth: number; opacity?: number }[];

export const calloutGap = 22;
export const calloutHeight = (width: number) => width < 480 ? 220 : 134;

export function HarnessCallout(p: { width: number; open: () => void; dismiss: () => void }) {
  const compact = () => p.width < 480;
  const height = () => calloutHeight(p.width);
  const width = computed(() => compact() ? Math.min(310, p.width * .83) : Math.min(p.width * .55, p.width - 245));
  const arcHeight = () => compact() ? 102 : height();
  const hover = signal(false);
  const entryColor = () => hover() ? theme().ink : theme().muted;

  // Coalesce pointer events and share two native animation channels across all seven marks.
  const x = createAnimatedValue(0), y = createAnimatedValue(0);
  const easing: TimingConfig = { duration: 500, easing: [.21, .61, .25, 1] };
  let frame: number | undefined, targetX = 0, targetY = 0;
  function drift(dx: number, dy: number) {
    targetX = dx;
    targetY = dy;
    if (frame !== undefined) return;
    frame = requestAnimationFrame(() => {
      frame = undefined;
      void x.timing(targetX, easing);
      void y.timing(targetY, easing);
    });
  }
  cleanup(() => { if (frame !== undefined) cancelAnimationFrame(frame) });
  function move(e: MouseEvent) {
    if (reduceMotion() || !p.width) return;
    drift((e.position.x / p.width - .5) * 6, (e.position.y / height() - .5) * 6);
  }
  function leave() {
    hover.set(false);
    drift(0, 0);
  }

  return <View style={{
    ...column, marginTop: calloutGap, height: height(), borderRadius: 24,
    backgroundColor: dark() ? "#2b2c31" : "#ffffff",
    backgroundImage: dark()
      ? "radial-gradient(ellipse at 84% 97%, #769ad91c, #769ad900 40%), radial-gradient(ellipse at 54% 85%, #9a89dc15, #9a89dc00 42%), linear-gradient(114deg, #2d2e31, #252831)"
      : "radial-gradient(ellipse at 84% 97%, #66a7ff1c, #66a7ff00 40%), radial-gradient(ellipse at 54% 85%, #9c90fb15, #9c90fb00 42%), linear-gradient(114deg, #ffffff, #fcfcff 50%, #fbfdff)",
    boxShadow: dark()
      ? "0 6px 16px #00000024, inset 0 1px 1px #ffffff26, inset 0 0 0 1px #ffffff0c"
      : "0 12px 28px -10px #34446b20, 0 3px 10px -3px #34446b10, 0 0 0 0.5px #33466e18, inset 0 1px 1px #ffffff"
  }}>
    <View focusVisibleStyle={ring(true)} role="button" testID="harness-callout" accessibilityLabel="接入常用 AI" onPress={p.open}
      onMouseEnter={e => { hover.set(true); move(e) }} onMouseMove={move} onMouseLeave={leave}
      style={{
        flex: 1, borderRadius: 24, cursor: "pointer", justifyContent: "center",
        alignItems: compact() ? "center" : "flex-start", paddingLeft: compact() ? 0 : 24, paddingTop: compact() ? 86 : 0, gap: 11
      }}
      activeStyle={{ opacity: .75 }}>
      <Text style={text(20, 600)}>一段对话，<Text style={{ color: theme().blue }}>多种视角</Text></Text>
      <View style={{ ...row, gap: 6 }}>
        <Text testID="harness-callout-link" style={text(14, 450, entryColor())}>配置可用 Harness</Text>
        <View style={{ transform: [{ translateX: hover() && !reduceMotion() ? 2 : 0 }], transitionProperty: "transform", transitionDuration: 160 }}>
          <Icon name="arrow_right" size={15} color={entryColor()} />
        </View>
      </View>
      <View style={{
        position: "absolute", top: compact() ? 7 : 0, right: compact() ? (p.width - width()) / 2 : p.width * .056,
        width: width(), height: arcHeight(), pointerEvents: "none"
      }}>
        <Each of={marks}>{mark => {
          const m = mark();
          const diameter = () => width() * m.size;
          const transform = [{ translateX: x.mul(m.depth) }, { translateY: y.mul(m.depth) }];
          return <View style={{
            ...center, position: "absolute", width: diameter(), height: diameter(), borderRadius: diameter() / 2,
            left: (m.x + (compact() ? .03 : 0)) * width() - diameter() / 2,
            top: ((compact() ? .56 : .53) + m.y * 1.12 * (compact() ? .85 : 1)) * arcHeight() - diameter() / 2,
            backgroundImage: dark() ? "linear-gradient(145deg, #ffffff30, #ffffff0e 60%, #ffffff1a)" : "linear-gradient(145deg, #ffffff, #ffffff96 65%, #ffffffda)",
            boxShadow: dark() ? "inset 0 1px 1px #ffffff45, 0 5px 12px #00000029" : "inset 0 1px 2px #ffffff, inset 0 -3px 5px #94b5ef20, 0 2px 4px #34446b0e, 0 8px 15px -4px #34446b26",
            transform: reduceMotion() ? undefined : transform
          }}>
            <AgentMark id={m.id} size={diameter() * .57} opacity={m.opacity} rotate={m.tilt}/>
          </View>;
        }}</Each>
      </View>
    </View>
    <View focusVisibleStyle={ring(true)} role="button" testID="dismiss-harness-callout" accessibilityLabel="关闭引导" onPress={p.dismiss}
      style={{ ...center, position: "absolute", right: 8, top: 8, height: 30, width: 30, borderRadius: 15, cursor: "pointer" }}
      hoverStyle={{ backgroundColor: theme().hover }}>
      <Icon name="x" size={15} />
    </View>
  </View>;
}
