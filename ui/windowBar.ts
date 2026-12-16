import {platform} from "nsh";
import {titleBar} from "nsh/desktop";

export const barHeight=58;
const mac=platform.os==="macos";

// The native group stays intact. Its first button lines up with the sidebar icons.
export const mainTitleBar=mac?{
  style:"hidden" as const,height:barHeight,controlsOffset:{x:24,y:22}
}:undefined;

// Native Shell reports no window geometry until the window is mounted.
export function controlsInset(fallback:number){
  return mac?(titleBar().left||92)+8:fallback;
}
