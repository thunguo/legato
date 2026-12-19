// Brand and data-visualization swatches for Canvas drawings.
// General controls and surfaces must stay on semantic tokens in ui/theme.json.

const scoreSwatches: Record<string, readonly [string, string, string, string]> = {
  codex: ["#4479d7", "#8671d9", "#86b9ff", "#b7a9ff"],
  claude: ["#cb6643", "#eb9e60", "#ffa37d", "#ffc994"],
  kimi: ["#197dbf", "#5bc4dc", "#6ab4fa", "#8adfe7"],
  antigravity: ["#9360d7", "#e98289", "#bf97ff", "#ffb699"],
  opencode: ["#52606b", "#8a9da8", "#bfced7", "#8fabc2"],
  pi: ["#20897f", "#8bb563", "#73d5c2", "#b4d69a"],
  dsh: ["#2457df", "#5999e9", "#729cff", "#8cbbff"],
};

export function agentScoreColors(id: string, isDark: boolean): readonly [string, string] {
  const pair = scoreSwatches[id] || scoreSwatches.opencode;
  return isDark ? [pair[2], pair[3]] : [pair[0], pair[1]];
}

export function quotaTickColor(isDark: boolean): string {
  return isDark ? "#c9ced6" : "#555f70";
}
