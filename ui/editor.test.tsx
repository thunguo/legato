import {test,expect} from "nsh/test";
import {diagnostics,excerpt,suggestions} from "./editor";
test("editor offsets include reversed selection and UTF-16 columns",()=>{
 const value="export const id = 1\n编辑🎻 test\nreturn id";
 const caret={line:1,column:4};
 expect(excerpt(value,{anchor:caret,head:caret}).body).toBe("编辑🎻 test");
 const span=excerpt(value,{anchor:{line:2,column:6},head:caret});
 expect(span.body).toBe(" test\nreturn");
 expect(span.start).toBe(2);
 expect(span.end).toBe(3);
});
test("completion and diagnostics use the current editor buffer",()=>{
 const file={root:"/example",path:"sample.ts",original:"",value:"const displayName = user.name;\n<<<<<<< HEAD\n"};
 expect(suggestions(file,"dis")[0].label).toBe("displayName");
 expect(diagnostics(file)[0].range.start.line).toBe(1);
 expect(diagnostics({...file,path:"config.json",value:"{ invalid "})[0].severity).toBe("error");
});
