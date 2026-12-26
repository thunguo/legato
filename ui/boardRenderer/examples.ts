// Deterministic fixtures. Only plain data crosses into the renderer.
// Replaying the patches in order exercises the same updates as a live board.
type Layout = string | { panel: Layout } | { column: Layout[] } | { row: Layout[]; ratio?: number[] };

type Example = {
  id: string;
  title: string;
  question: string;
  steps: {
    title: string;
    caption: string;
    patch: {
      layout?: Layout;
      components?: Record<string, { type?: string; data: Record<string, unknown> }>;
    };
  }[];
};

function opening(title: string, items: { id: string; label: string; icon: string }[]) {
  return {
    layout: { panel: { column: ["heading", "topics"] } },
    components: {
      heading: { type: "text", data: { variant: "hero", eyebrow: "正在查找", title } },
      topics: { type: "topics", data: { variant: "expanded", focus: items[0].id, items } },
    },
  };
}

const weatherQuestion = "今天多伦多天气如何？";
const windScene = {
  type: "html",
  data: {
    alt: "多伦多 14:45，阴天，阵风每小时 50 公里。气温零下 1.3 度，体感约零下 8 度。",
    body: `<div style="text-align:center">
      <svg viewBox="0 0 480 112" fill="none" stroke-linecap="round" stroke-linejoin="round" stroke-width="2.8">
        <path d="M64 48a14 14 0 0 1 0-28 20 20 0 0 1 38 4 12 12 0 1 1 1 24Z" stroke="var(--muted)" fill="var(--soft)"/>
        <g stroke="var(--blue)">
          <path d="M47 66h42a6 6 0 1 0-6-6M57 78h60a6 6 0 1 0-6-6M45 90h46a6 6 0 1 1-6 6"/>
          <path d="M184 37H290m-7-6 7 6-7 6M159 58H315m-7-6 7 6-7 6M184 79H290m-7-6 7 6-7 6"/>
        </g>
        <g stroke="var(--orange)">
          <circle cx="397" cy="30" r="19"/>
          <path d="M360 98l4-21q2-12 22-12h22q19 0 21 12l4 21M375 54q20 10 44-1l3 10q-25 11-49 0Z"/>
          <path d="M375 56q-15 0-25-10l-8 8q15 13 31 8M384 67l-7 26h10l5-24"/>
        </g>
      </svg>
      <div style="display:flex;justify-content:space-around;gap:10px">
        <div>当前阵风<br><strong style="color:var(--blue)">50 km/h</strong></div>
        <div>体感温度<br><strong style="color:var(--orange)">−8 °C</strong></div>
      </div>
    </div>`,
  },
};

const weather: Example = {
  id: "weather",
  title: "天气查询",
  question: weatherQuestion,
  steps: [
    {
      title: "提出问题",
      caption: "正在确认多伦多当地的观测时间。",
      patch: {
        layout: { panel: "heading" },
        components: {
          heading: { type: "text", data: { variant: "hero", eyebrow: "正在思考", title: weatherQuestion } },
        },
      },
    },
    {
      title: "查询范围",
      caption: "我先查气温和体感，再核对降水概率和阵风。",
      patch: opening(weatherQuestion, [
        { id: "temp", label: "气温与体感", icon: "thermometer" },
        { id: "rain", label: "雨雪预报", icon: "snow" },
        { id: "wind", label: "风力", icon: "wind" },
      ]),
    },
    {
      title: "解释体感",
      caption: "风会带走皮肤附近的暖空气，让身体散热更快。",
      patch: {
        layout: { column: [{ panel: { column: ["heading", "topics"] } }, { panel: "scene" }] },
        components: {
          heading: {
            data: {
              variant: "heading",
              eyebrow: "多伦多 14:45 · 气温 −1.3 °C",
              title: "为什么体感比实际气温低？",
            },
          },
          topics: { data: { variant: "compact", focus: "wind" } },
          scene: windScene,
        },
      },
    },
    {
      title: "完整预报",
      caption: "明天的阵风比今天更强，出行前可以再核对官方预警。",
      patch: {
        layout: {
          column: [
            "heading",
            { panel: "scene" },
            { row: [{ panel: "peaks" }, { panel: "rain" }, { panel: "warning" }], ratio: [2, 1, 1] },
            "next",
          ],
        },
        components: {
          heading: { data: { title: "阴天，风大，体感约 −8 °C" } },
          peaks: {
            type: "chart",
            data: {
              kind: "bar", title: "最高阵风", unit: "km/h",
              values: [{ label: "今天", value: 60 }, { label: "明天", value: 67 }],
            },
          },
          rain: {
            type: "chart",
            data: { kind: "ring", title: "最高降水概率", unit: "%", max: 100, value: 8 },
          },
          warning: {
            type: "callout",
            data: { kind: "warning", title: "尚未确认", text: "官方大风预警状态待核对。" },
          },
          next: {
            type: "suggestions",
            data: {
              items: [
                { icon: "warning", title: "核对大风预警", description: "明天的阵风更强", prompt: "请核对多伦多最新的官方大风预警。" },
                { icon: "cloud", title: "查看一周天气", description: "对比每天的体感温度", prompt: "请帮我查看多伦多未来一周的天气和体感温度。" },
              ],
            },
          },
        },
      },
    },
  ],
};

const switching = {
  type: "graph",
  data: {
    title: "切换会话时的页面处理",
    nodes: [
      { id: "entry", label: "切换会话", icon: "panel", tone: "blue" },
      { id: "cache", label: "已有页面？", shape: "decision", tone: "purple" },
      { id: "hit", label: "直接复用", icon: "check", tone: "green" },
      { id: "miss", label: "重新构建", icon: "refresh", tone: "orange" },
      { id: "layout", label: "页面排版", icon: "monitor" },
    ],
    edges: [
      { from: "entry", to: "cache" },
      { from: "cache", to: "hit", label: "有" },
      { from: "cache", to: "miss", label: "无" },
      { from: "hit", to: "layout" },
      { from: "miss", to: "layout" },
    ],
  },
};

const performance: Example = {
  id: "performance",
  title: "性能排查",
  question: "切换会话总是卡顿，能让 Mac 应用整体快 50 倍吗？",
  steps: [
    {
      title: "排查方向",
      caption: "先定位最慢的操作，再测量每次切换的耗时。",
      patch: opening("Mac 应用慢在哪儿？", [
        { id: "sidebar", label: "侧栏操作", icon: "panel" },
        { id: "startup", label: "应用启动", icon: "power" },
        { id: "refresh", label: "界面刷新", icon: "refresh" },
      ]),
    },
    {
      title: "定位瓶颈",
      caption: "正在检查切回最近的会话时，是否重复创建了整个页面。",
      patch: {
        layout: {
          column: [
            { row: [{ panel: { column: ["heading", "topics"] } }, { panel: "goal" }], ratio: [2, 1] },
            { panel: "flow" },
          ],
        },
        components: {
          heading: { data: { variant: "heading", eyebrow: "正在构建切换测试" } },
          topics: { data: { variant: "compact" } },
          goal: {
            type: "metric",
            data: { label: "整体提速目标", prefix: "约 ", value: 50, unit: "倍", detail: "实际效果待测" },
          },
          flow: switching,
        },
      },
    },
    {
      title: "测量耗时",
      caption: "模拟切换十次，重建页面时最长卡顿达到 208 毫秒。",
      patch: {
        layout: {
          column: [
            "heading",
            { row: [{ panel: "timings" }, { panel: "latency" }], ratio: [2, 1] },
            { panel: "flow" },
          ],
        },
        components: {
          heading: { data: { title: "重建页面会造成明显卡顿", eyebrow: "调试版 · 切换测试" } },
          timings: {
            type: "chart",
            data: {
              title: "连续切换耗时 · 模拟数据", kind: "line", unit: "ms",
              values: [162, 107, 174, 151, 188, 121, 208, 132, 145, 106]
                .map((value, i) => ({ label: String(i + 1), value })),
            },
          },
          latency: {
            type: "metric",
            data: { label: "最长卡顿", value: 208, unit: "ms", better: "lower", detail: "每次重建页面" },
          },
        },
      },
    },
    {
      title: "对比结果",
      caption: "切回最近的会话可以直接复用页面。单项测试提升不代表整个应用提速 50 倍。",
      patch: {
        layout: {
          column: [
            "heading",
            {
              row: [
                { panel: { column: ["latency", "comparison"] } },
                { column: [{ panel: "action" }, { panel: "checks" }] },
              ],
              ratio: [3, 2],
            },
            { panel: "flow" },
            "next",
          ],
        },
        components: {
          heading: { data: { title: "切回最近的会话，直接复用页面" } },
          latency: { data: { previous: 208, value: 11, detail: "复用最近两个已完成会话的页面" } },
          comparison: {
            type: "chart",
            data: {
              kind: "bar", unit: "ms", title: "最长卡顿对比",
              values: [
                { label: "重建页面", value: 208, tone: "orange" },
                { label: "复用页面", value: 11, tone: "green" },
              ],
            },
          },
          action: { type: "callout", data: { kind: "action", title: "需要你做", text: "重新构建并启动应用。" } },
          checks: {
            type: "checklist",
            data: {
              title: "验证结果",
              items: [
                { id: "merge", label: "合入本地 main", status: "done" },
                { id: "suite", label: "全量测试", status: "failed", detail: "1 项失败，单独重跑通过" },
                { id: "reflow", label: "任务完成时的重新排版", status: "pending" },
                { id: "limit", label: "限制手绘图的刷新频率", status: "pending" },
              ],
            },
          },
          next: {
            type: "suggestions",
            data: {
              items: [
                { icon: "test", title: "复查失败测试", prompt: "请重新运行全量测试，确认失败项是否稳定复现。" },
                { icon: "lightbulb", title: "排查剩余卡顿", prompt: "请继续排查重新排版和手绘图的刷新频率。" },
              ],
            },
          },
        },
      },
    },
  ],
};

const folders = [
  { id: "a", label: "现有实例", note: "运行中", icon: "monitor", tone: "purple" },
  { id: "b", label: "新实例", note: "尚未启动", icon: "monitor", tone: "blue" },
  { id: "main", label: "默认目录", note: "现有任务", shape: "folder", tone: "orange" },
];

const instances: Example = {
  id: "instances",
  title: "多开与数据隔离",
  question: "再开一个应用实例，会干扰正在运行的任务吗？",
  steps: [
    {
      title: "检查范围",
      caption: "先确认能否多开，再看看新实例会读写哪些数据。",
      patch: opening("多开应用会影响现有任务吗？", [
        { id: "lock", label: "多开限制", icon: "lock" },
        { id: "storage", label: "共用任务数据", icon: "database" },
        { id: "build", label: "构建覆盖旧版", icon: "package" },
      ]),
    },
    {
      title: "默认目录",
      caption: "两个实例默认使用同一目录。正在确认能否为新实例单独存放任务。",
      patch: {
        layout: { column: [{ panel: { column: ["heading", "topics"] } }, { panel: "paths" }, "legend"] },
        components: {
          heading: { data: { variant: "heading", eyebrow: "正在检查数据目录" } },
          topics: { data: { variant: "compact", focus: "storage" } },
          paths: {
            type: "graph",
            data: {
              title: "默认配置 · 共享数据目录",
              nodes: folders,
              edges: [{ from: "a", to: "main" }, { from: "b", to: "main", dashed: true }],
            },
          },
          legend: { type: "text", data: { variant: "caption", text: "实线表示现有路径，虚线表示计划路径。" } },
        },
      },
    },
    {
      title: "独立目录方案",
      caption: "只调整新实例的存储位置，保留现有实例的路径。新实例还没有启动。",
      patch: {
        components: {
          heading: { data: { eyebrow: "隔离方案 · 尚未执行", title: "让新实例使用独立目录" } },
          paths: {
            data: {
              title: "两个实例分别存放任务",
              nodes: [...folders, { id: "temp", label: "独立目录", note: "计划新建", shape: "folder", tone: "green" }],
              edges: [{ from: "a", to: "main" }, { from: "b", to: "temp", dashed: true }],
            },
          },
        },
      },
    },
  ],
};

// Each teaching frame replaces just the illustration. The HTML contains
// the final geometry; the WebView never runs an example-specific script.
function searchRange(lo: number, hi: number) {
  const values = [2, 4, 7, 11, 15, 19, 23];
  const mid = Math.floor((lo + hi) / 2);
  const value = values[mid];
  const active = value === 15 ? "var(--green)" : "var(--blue)";
  const comparison = value === 15 ? "15 = 15" : value < 15 ? "11 &lt; 15" : "19 &gt; 15";
  const cells = values.map((n, i) => {
    const color = i === mid ? active : i < lo || i > hi ? "var(--muted)" : "var(--ink)";
    const x = 36 + i * 68;
    return `<g fill="${color}">
      <text x="${x}" y="20" font-size="18">${i}</text>
      <rect x="${x - 29}" y="31" width="58" height="50" rx="9" opacity="${i === mid ? 0.17 : 0.055}"/>
      <text x="${x}" y="64" font-size="25" font-weight="600">${n}</text>
    </g>`;
  });
  return {
    body: `<div style="text-align:center">
      <svg viewBox="0 0 480 124" text-anchor="middle">
        ${cells.join("")}
        <rect x="${7 + lo * 68}" width="${(hi - lo) * 68 + 58}" y="89" height="4" rx="2" fill="${active}"/>
        <path d="M${36 + mid * 68} 100l-10 13h20Z" fill="${active}"/>
      </svg>
      <strong style="color:${active}">${comparison}</strong>　中点下标 ${mid}
    </div>`,
    alt: `数组 ${values.join("、")}。当前区间 [${lo}, ${hi}]，下标 ${mid} 的值为 ${value}。`,
  };
}

const search: Example = {
  id: "search",
  title: "二分查找",
  question: "怎样用二分查找在有序数组中找到 15？",
  steps: [
    {
      title: "第一次比较",
      caption: "下标 3 的值是 11，小于目标值 15。下一步只查右半区。",
      patch: {
        layout: { column: ["heading", { panel: "array" }, "method"] },
        components: {
          heading: { type: "text", data: { title: "在有序数组中查找 15", eyebrow: "搜索区间 [0, 6]" } },
          array: { type: "html", data: searchRange(0, 6) },
          method: { type: "text", data: { variant: "caption", text: "下标从 0 开始。取左右边界的平均值，向下取整得到中点下标。" } },
        },
      },
    },
    {
      title: "第二次比较",
      caption: "下标 5 的值是 19，大于 15。排除 19 和它右边的元素。",
      patch: { components: {
        heading: { data: { eyebrow: "搜索区间 [4, 6]" } },
        array: { data: searchRange(4, 6) },
      } },
    },
    {
      title: "命中目标",
      caption: "最后只剩一个候选值。经过三次比较，在下标 4 找到了 15。",
      patch: { components: {
        heading: { data: { title: "在下标 4 找到了 15", eyebrow: "搜索区间 [4, 4]" } },
        array: { data: searchRange(4, 4) },
      } },
    },
  ],
};

const branches = [
  { id: "compile", label: "编译检查" },
  { id: "unit", label: "单元测试" },
  { id: "ui", label: "界面测试" },
];
const links = branches.flatMap(({ id }) => [
  { from: "prepare", to: id },
  { from: id, to: "gate" },
]);

// One set of simulated results feeds the graph, checklist and progress bar.
function testResults(unit: string, ui: string, attempt: number, gate: string) {
  const states = ["done", unit, ui];
  const results = branches.map((branch, i) => ({
    ...branch,
    status: states[i],
    ...(branch.id === "ui" ? { attempt } : {}),
  }));
  const release = { id: "gate", label: "发布检查", status: gate };
  return {
    pipeline: {
      type: "graph",
      data: {
        title: "三条分支全部通过后才能发布",
        nodes: [
          { id: "prepare", label: "准备环境", status: "done" },
          ...results,
          release,
        ],
        edges: links,
      },
    },
    checks: { type: "checklist", data: { title: "测试结果", items: [...results, release] } },
    passed: {
      type: "progress",
      data: { label: "已通过的分支", value: states.filter(s => s === "done").length, total: states.length },
    },
  };
}

const parallel: Example = {
  id: "parallel",
  title: "并行测试",
  question: "同时跑编译检查、单元测试和界面测试。都通过后再检查能否发布。",
  steps: [
    {
      title: "并行执行",
      caption: "编译检查已通过，单元测试和界面测试正在同时运行。",
      patch: {
        layout: {
          column: [
            "heading",
            { row: [{ panel: "pipeline" }, { panel: "checks" }], ratio: [2, 1] },
            { panel: "passed" },
          ],
        },
        components: {
          heading: { type: "text", data: { eyebrow: "发布前验证", title: "正在并行检查三个分支" } },
          ...testResults("running", "running", 1, "pending"),
        },
      },
    },
    {
      title: "发现失败",
      caption: "单元测试已通过，界面测试发现问题。发布检查需要等待重试结果。",
      patch: { components: {
        heading: { data: { title: "界面测试失败，暂停发布" } },
        ...testResults("done", "failed", 1, "blocked"),
      } },
    },
    {
      title: "重新测试",
      caption: "只重跑失败的界面测试。其余两项保留上次的通过结果。",
      patch: { components: {
        heading: { data: { title: "正在重试界面测试" } },
        ...testResults("done", "running", 2, "pending"),
      } },
    },
    {
      title: "通过检查",
      caption: "界面测试在第二次尝试时通过。发布检查也已通过，尚未执行发布。",
      patch: { components: {
        heading: { data: { title: "所有分支和发布检查均已通过" } },
        ...testResults("done", "done", 2, "done"),
      } },
    },
  ],
};

function curve(px: number, py: number, qx: number, qy: number) {
  const p = `${px} ${py}`;
  const q = `${qx} ${qy}`;
  return {
    alt: `三次贝塞尔曲线。端点 A(56,137)、B(544,137)，控制点 P(${px},${py})、Q(${qx},${qy})。`,
    body: `<div style="text-align:center">
      <svg viewBox="0 0 600 260" fill="none" stroke-linecap="round">
        <path d="M56 137 C${p} ${q} 544 137" stroke="var(--blue)" stroke-width="4"/>
        <path d="M56 137 L${p} M544 137 L${q}" stroke="var(--orange)" stroke-width="2.5" stroke-dasharray="6 6"/>
        <g fill="var(--blue)" font-size="24" text-anchor="middle">
          <circle cx="56" cy="137" r="7"/><text x="56" y="174">A</text>
          <circle cx="544" cy="137" r="7"/><text x="544" y="174">B</text>
        </g>
        <g fill="var(--orange)" font-size="24" text-anchor="middle">
          <circle cx="${px}" cy="${py}" r="7"/><text x="${px}" y="${py - 15}">P</text>
          <circle cx="${qx}" cy="${qy}" r="7"/><text x="${qx}" y="${qy > 137 ? qy + 32 : qy - 15}">Q</text>
        </g>
      </svg>
      <span style="color:var(--blue)">● 端点 A、B</span>　<span style="color:var(--orange)">● 控制点 P、Q</span>
    </div>`,
  };
}

const bezier: Example = {
  id: "bezier",
  title: "贝塞尔曲线",
  question: "移动三次贝塞尔曲线的两个控制点，会发生什么变化？",
  steps: [
    {
      title: "直线",
      caption: "固定左右两个端点。当两个控制点也落在线段 AB 上时，曲线呈直线。",
      patch: {
        layout: { column: ["heading", { panel: "geometry" }] },
        components: {
          heading: { type: "text", data: { title: "四个点在同一直线上", eyebrow: "三次贝塞尔曲线" } },
          geometry: { type: "html", data: curve(205, 137, 395, 137) },
        },
      },
    },
    {
      title: "拱形",
      caption: "两个控制点一起向上移动。两端位置不变，曲线向上拱起。",
      patch: { components: {
        heading: { data: { title: "同时上移两个控制点" } },
        geometry: { data: curve(190, 45, 410, 45) },
      } },
    },
    {
      title: "S 形",
      caption: "把右侧控制点 Q 移到线段 AB 下方。曲线在中间改变弯曲方向。",
      patch: { components: {
        heading: { data: { title: "两个控制点分居上下，形成 S 形" } },
        geometry: { data: curve(197, 39, 403, 206) },
      } },
    },
  ],
};

export const examples = [weather, performance, instances, search, parallel, bezier];
