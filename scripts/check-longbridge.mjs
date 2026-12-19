// Run the library's own spec checker from the exact nsh.lock revision.
import {readFileSync} from "node:fs";
import {homedir} from "node:os";
import {join} from "node:path";
import {fileURLToPath,pathToFileURL} from "node:url";

const root=fileURLToPath(new URL("../",import.meta.url));
const read=file=>readFileSync(join(root,file),"utf8");
const pkg=JSON.parse(read("nsh.lock")).packages.find(p=>p.name==="nsh-longbridge");
const cache=process.env.NSH_HOME||join(homedir(),".nsh");
const checker=join(cache,"nshms",pkg.dir,"mcp/check.mjs");
const {checkUsage}=await import(pathToFileURL(checker).href);
const files=[...read("docs/design/components.md").matchAll(/^## \[([^\]]+\.tsx)\]/gm)].map(m=>m[1]);
if(!files.length)throw new Error("Missing component inventory");
files.push("ui/design.ts","ui/theme.json");
let errors=0,unchecked=0;
for(const file of files){
  const result=checkUsage({code:read(file),dir:root,language:file.endsWith(".json")?"json":"tsx"});
  errors+=result.problems.length;
  unchecked+=result.unchecked.length;
  if(result.problems.length||result.unchecked.length)console.log(file,result.text);
}
console.log(files.length+" files, "+errors+" problems, "+unchecked+" manual checks");
if(errors)process.exitCode=1;
