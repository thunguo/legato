import { Image } from "nsh";
import { dark, Icon, theme } from "./common";
import antigravity from "./icons/antigravity.svg";
import claude from "./icons/claude.svg";
import codex from "./icons/codex-mark.svg";
import deepseek from "./icons/deepseek.svg";
import kimi from "./icons/kimi.svg";
import opencode from "./icons/opencode.svg";
import pi from "./icons/pi.svg";

const marks = { antigravity, agy: antigravity, claude, codex, deepseek, dsh: deepseek, kimi, opencode, pi };
export type AgentMarkId = keyof typeof marks;

export function AgentMark(p: { id: string; size: number; rotate?: number; opacity?: number }) {
  const known = () => Object.prototype.hasOwnProperty.call(marks, p.id);
  const tint = () => {
    if (dark() && ["pi", "kimi", "opencode"].includes(p.id)) return theme().ink;
    return p.id === "opencode" ? theme().ink : undefined;
  };
  return <If when={known()} else={<Icon name="layers" size={p.size}/>}>
    <Image src={marks[p.id as AgentMarkId]} fadeDuration={0} style={{
      width: p.size, height: p.size, flexShrink: 0, objectFit: "contain",
      tintColor: tint(), rotate: p.rotate, opacity: p.opacity
    }}/>
  </If>;
}
