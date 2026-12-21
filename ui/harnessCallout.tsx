import { Button, Card } from "nsh-longbridge";
import { Text, View, cleanup, computed, createAnimatedValue, reduceMotion, signal, type MouseEvent, type TimingConfig } from "nsh";
import { center, column, Icon, row, text, theme } from "./common";
import { tr } from "./i18n/index.ts";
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

  return <Card style={{...column,marginTop:calloutGap,height:height(),padding:0,gap:0}}>
    <Button variant="ghost" testID="harness-callout" accessibilityLabel={tr("连接你的第一个执行者","Connect your first agent")} onPress={p.open}
      onMouseEnter={e => { hover.set(true); move(e) }} onMouseMove={move} onMouseLeave={leave}
      style={{
        flex: 1, flexDirection:"column",height:"auto", cursor: "pointer", justifyContent: "center",
        alignItems: compact() ? "center" : "flex-start", paddingLeft: compact() ? 0 : 24, paddingTop: compact() ? 86 : 0, gap: 11
      }}
      activeStyle={{ opacity: .75 }}>
      <Text style={text(20, 600)}>{tr("一段对话，","One thread, ")}<Text style={{ color: theme().primary }}>{tr("多种视角","many perspectives")}</Text></Text>
      <View style={{ ...row, gap: 6 }}>
        <Text testID="harness-callout-link" style={text(14, 450, entryColor())}>{tr("连接你的第一个执行者","Connect your first agent")}</Text>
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
            backgroundColor: theme().raised, borderWidth:1, borderColor:theme().line, boxShadow:theme().shadow,
            transform: reduceMotion() ? undefined : transform
          }}>
            <AgentMark id={m.id} size={diameter() * .57} opacity={m.opacity} rotate={m.tilt}/>
          </View>;
        }}</Each>
      </View>
    </Button>
    <Button variant="ghost" iconOnly testID="dismiss-harness-callout" accessibilityLabel={tr("关闭引导","Dismiss")} onPress={p.dismiss}
      style={{ position:"absolute",right:8,top:8 }}>
      <Icon name="x" size={15}/>
    </Button>
  </Card>;
}
