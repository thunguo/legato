// nsh-designme 0.3.1 · zhining99/nsh-desginme@1fad997e · MIT
// Selected declarations from src/theme.ts. Only the export modifiers were added.
export type ThemeStyle = "blueprint" | "soft" | "studio";
export type ColorMode = "light" | "dark";

export interface Radii {
  card: number;
  lg: number;
  inner: number;
  sm: number;
  xs: number;
  tiny: number;
  field: number;
  box: number;
  tag: number;
  pill: number;
}

export interface Shadows {
  card: string;
  pop: string;
  toast: string;
  lift: string;
  softRing: string;
  onTint: string;
  onTintHover: string;
}

export interface MotionTokens {
  fast: number;
  base: number;
  slow: number;
  enter: number;
  exit: number;
  press: number;
  glide: number;
  ease: `cubic-bezier(${string})`;
  easeIO: `cubic-bezier(${string})`;
  /** Scale and tilt overshoot by 3.5%, then settle: designme's --dm-ease-pop. */
  easePop: `cubic-bezier(${string})`;
  /** The style's own settle curve; designme maps --dm-ease-spring to --dm-ease. */
  easeSpring: `cubic-bezier(${string})`;
  blurIn: number;
  stagger: number;
}

export const radii = (style: ThemeStyle): Radii =>
  style === "blueprint"
    ? { card: 0, lg: 0, inner: 0, sm: 0, xs: 0, tiny: 0, field: 0, box: 0, tag: 0, pill: 0 }
    : style === "studio"
      ? { card: 22, lg: 24, inner: 10, sm: 8, xs: 6, tiny: 4, field: 10, box: 16, tag: 999, pill: 999 }
      : { card: 20, lg: 25, inner: 15, sm: 10, xs: 5, tiny: 3, field: 10, box: 14, tag: 7, pill: 999 };

export const motion = (style: ThemeStyle): MotionTokens =>
  style === "blueprint"
    ? {
        fast: 140, base: 300, slow: 440, enter: 220, exit: 120, press: 60, glide: 160,
        ease: "cubic-bezier(.65,0,.25,1)", easeIO: "cubic-bezier(.65,0,.25,1)",
        easePop: "cubic-bezier(.34,1.3,.64,1)", easeSpring: "cubic-bezier(.65,0,.25,1)",
        blurIn: 0, stagger: 14,
      }
    : style === "studio"
      ? {
          fast: 220, base: 340, slow: 560, enter: 340, exit: 220, press: 60, glide: 220,
          ease: "cubic-bezier(.23,1,.32,1)", easeIO: "cubic-bezier(.65,0,.35,1)",
          easePop: "cubic-bezier(.23,1,.32,1)", easeSpring: "cubic-bezier(.23,1,.32,1)",
          blurIn: 0, stagger: 30,
        }
      : {
          fast: 220, base: 450, slow: 700, enter: 360, exit: 160, press: 60, glide: 260,
          ease: "cubic-bezier(.22,1,.36,1)", easeIO: "cubic-bezier(.65,0,.35,1)",
          easePop: "cubic-bezier(.34,1.3,.64,1)",
          easeSpring: "cubic-bezier(.22,1,.36,1)", blurIn: 6, stagger: 24,
        };
