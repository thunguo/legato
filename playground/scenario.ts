import { batch, cleanup, computed, signal } from "nsh";

type Scripted = "button" | "copy" | "status";
export type Subject = Scripted | "palette" | "menu" | "segments" | "preview" | "search" | "compose" | "decisions" | "versions" | "trail" | "tree" | "time" | "team" | "choice" | "node" | "output" | "options" | "type";
export const scripted=(value:Subject):value is Scripted=>value==="button"||value==="copy"||value==="status";
export type State = "idle" | "busy" | "failed" | "done" | "disabled";
export type Path = "pass" | "retry";
export const stateNames: Record<State, string> = {
  idle: "默认", busy: "处理中", failed: "失败", done: "成功", disabled: "禁用"
};
export const paths: Record<Path, State[]> = {
  pass: ["idle", "busy", "done"],
  retry: ["idle", "busy", "failed", "busy", "done"]
};
export const descriptions: Record<Scripted, Record<State, string>> = {
  button: { idle: "等待测试", busy: "正在测试连接…", failed: "连接超时", done: "连接正常", disabled: "执行者不可用" },
  copy: { idle: "复制命令", busy: "正在复制…", failed: "复制失败", done: "已复制", disabled: "没有可复制的内容" },
  status: { idle: "已发现", busy: "正在检查…", failed: "需要登录", done: "已就绪", disabled: "未安装" }
};

export function scenario() {
  const subject = signal<Subject>("button");
  const path = signal<Path>("retry");
  const steps = computed(() => paths[path()]);
  const state = signal<State>("idle");
  const index = signal(0), playing = signal(false), slow = signal(false);
  const log = signal<{ id: number; time: number; source: string; value: string }[]>([]);
  let seq = 0, origin = Date.now(), timer: number | undefined;
  function record(source: string, value: string) {
    const entry = { id: ++seq, time: Date.now() - origin, source, value };
    log.update(items => [entry, ...items].slice(0, 40));
  }
  function stop() {
    clearTimeout(timer);
    timer = undefined;
    playing.set(false);
  }
  cleanup(stop);
  function select(next: State, source: string, at = steps().indexOf(next)) {
    index.set(at);
    state.set(next);
    const key = subject();
    if (scripted(key)) record(source, descriptions[key][next]);
  }
  function reset() {
    stop();
    origin = Date.now();
    log.set([]);
    select("idle", "初始");
  }
  function switchTo(next: Subject) {
    batch(() => {
      subject.set(next);
      reset();
    });
  }
  // The sequence drives the preview only. No CLI, clipboard, service or app client is used.
  function tick() {
    const next = index() + 1;
    if (next >= steps().length) { stop(); return; }
    timer = setTimeout(() => {
      select(steps()[next], "重放", next);
      tick();
    }, (slow() ? 2 : 1) * (state() === "busy" ? 900 : 660));
  }
  function replay() {
    reset();
    playing.set(true);
    tick();
  }
  function step() {
    stop();
    const at = (index() + 1) % steps().length;
    select(steps()[at], "单步", at);
  }
  function simulate(value: State) {
    stop();
    select(value, "指定");
  }
  function act() {
    if (state() === "busy" || state() === "disabled") return;
    const retry = state() === "failed";
    stop();
    select("busy", retry ? "重试" : "点击", retry ? steps().lastIndexOf("busy") : 1);
    const outcome = path() === "retry" && !retry ? "failed" : "done";
    timer = setTimeout(() => {
      timer = undefined;
      select(outcome, "回执");
    }, slow() ? 1800 : 900);
  }
  function setPath(value: Path) {
    path.set(value);
    reset();
  }
  reset();
  return { subject, switchTo, path, steps, state, index, playing, slow, log,
    record, stop, reset, setPath, replay, step, simulate, act };
}
export type Scene = ReturnType<typeof scenario>;
