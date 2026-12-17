"""Local test server. Model responses are synthetic."""
import json, threading, hashlib, gzip, uuid, http.server
marks=['U1·兼容 v1；不要改旧接口。\n记录号 042。','A1·已保留旧接口，并增加适配层。','U2·逐项检查兼容性。','A2·① 保留旧字段。② 补上空数组测试。','U3·只处理第二项。']
def encode(v):return json.dumps(v,ensure_ascii=False,separators=(',',':'))
def blocks(raw):
    for m in raw:
        if m.get('role') not in ('user','assistant'):continue
        c=m.get('content',[])
        if isinstance(c,str):yield m['role'],c
        else:
            for x in c:
                if isinstance(x,dict) and 'text' in x:yield m['role'],x['text']
def check(rows,ids):
    seq=[]
    for role,t in rows:
        for i in sorted((i for i,x in enumerate(marks) if x in t),key=lambda i:t.index(marks[i])):
            seq.extend([{'id':i+1,'role':role,'literal':True}]*t.count(marks[i]))
    assert [x['id']-1 for x in seq]==ids,seq
    return seq
class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self,*a):pass
    def reply(self,data,mime='application/json',status=200):
        body=data.encode()
        self.send_response(status); self.send_header('Content-Type',mime); self.send_header('Content-Length',str(len(body))); self.end_headers()
        try:self.wfile.write(body)
        except BrokenPipeError:pass
    def do_GET(self):
        if self.headers.get('Upgrade','').lower()=='websocket':
            self.server.upgrades+=1
            # Simulate a network path which cannot upgrade the connection.
            return self.reply('{}',status=400)
        self.reply('{"data":[],"object":"list"}')
    def do_POST(self):
        raw=self.rfile.read(int(self.headers.get('Content-Length','0')))
        if self.headers.get('Content-Encoding')=='gzip':raw=gzip.decompress(raw)
        if not raw.startswith(b'{'):self.send_error(400);return
        msg=json.loads(raw)
        if 'count_tokens' in self.path:return self.reply('{"input_tokens":100}')
        tool=self.server.tool
        reply=getattr(self.server,'answers',{}).get('claude' if '/messages' in self.path else 'codex')
        if getattr(self.server,'continuous',False):
            query=encode(list(blocks(msg.get('input',msg.get('messages',[])))))
            if '只读审查当前变更' in query:
                fixed="return items.at(0)" in query
                reply=encode({"pass":fixed,"summary":"复核通过" if fixed else "请修复兼容问题","issues":[] if fixed else [{"path":"compat.ts","line":2,"message":"旧接口在空数组上应保留 undefined 返回值"}]})
            elif '仅修复下面列出的问题' in query:
                tool=('mcp__legato__legato_edit',dict(path='compat.ts',old='return items[1];',new='return items.at(0);'))
                reply='已完成修复'
            else:
                tool=('mcp__legato__legato_edit',dict(path='compat.ts',old='return items[0];',new='return items[1];'))
                reply='已修改首项读取逻辑'
        if getattr(self.server,'auto',False):
            raw=encode(list(blocks(msg.get('input',msg.get('messages',[])))))
            if 'LEGATO_INTENT_V1' in raw:
                if '每周五' in raw.split('用户原话 ')[-1]:
                    reply=encode(dict(kind='automation',name='周五双审',prompt='检查项目，是否修复由我决定',trigger='weekly',day=5,time='15:00',team=['claude','codex'],mode='compare',harness='claude'))
                elif '这个项目以后' in raw.split('用户原话 ')[-1]:
                    reply=encode(dict(kind='instruction',body='使用 pnpm'))
                elif '记住' in raw:
                    reply=encode(dict(kind='memory',scope='session',body='保留旧版客户端'))
                elif '持续审查' in raw.split('用户原话 ')[-1]:
                    reply=encode(dict(kind='review',reviewer='claude',developer='codex',enabled=True))
                else:
                    reply=encode(dict(kind='automation',name='每日兼容性审查',prompt='审查上一次检查以来的提交，优先跟进未解决的兼容性问题。',trigger='daily',time='09:00',harness='codex'))
            elif 'LEGATO_AUTOMATION_V1' in raw:
                reply=encode(dict(name='每日兼容性审查',prompt='审查上一次检查以来的提交，优先跟进未解决的兼容性问题。',trigger='daily',time='09:00',harness='codex'))
            else:
                reply='已核对接口变更，旧版客户端的返回字段均保留。建议补充一条空数组回归测试。'
        if getattr(self.server,'memory',False):
            raw=encode(list(blocks(msg.get('input',msg.get('messages',[])))))
            if 'LEGATO_MEMORY_V1' in raw:
                reply=encode(dict(items=[dict(scope='user',body='审查时用中文回复。',quote='审查意见用中文',conflict=False),dict(scope='project',body='项目长期支持旧版客户端。',quote='保留旧客户端',conflict=False)]))
            else:
                reply='收到。后续审查会关注接口兼容性。'
        if getattr(self.server,'flow',False):
            raw=encode(list(blocks(msg.get('input',msg.get('messages',[])))))
            if 'LEGATO_GRAPH_V1' in raw:
                def node(key,title,kind,harness,deps,prompt):
                    return dict(id=key,title=title,kind=kind,harness=harness,deps=deps,prompt=prompt)
                graph=[node('inspect','定位空数组问题','read','codex',[],'检查数组首项读取逻辑'),
                       node('implement','补充边界处理','write','claude',['inspect'],'为 compat.ts 实现 guard，保留原有接口')]
                dep='implement'
                if '增加一个人工确认节点' in raw:
                    graph.append(node('confirm','核对修改范围','human','codex',['implement'],'补丁已就绪。是否交给 Codex 审查？'))
                    dep='confirm'
                graph.append(node('review','复核兼容性','read','codex',[dep],'审查这次实际提交的补丁'))
                proposal=dict(title='空数组兼容性修复',nodes=graph)
                reply=encode(dict(kind='workflow',graph=proposal) if 'LEGATO_INTENT_V1' in raw else proposal)
            elif '本节点任务：为 compat.ts 实现 guard' in raw:
                tool=('mcp__legato__legato_edit',{'path':'compat.ts','old':'return items[0];','new':'if (!items.length) return undefined;\n  return items[0];'})
                reply='已增加空数组保护，原接口保持不变。'
            elif '本节点任务：审查这次' in raw:
                reply='检查了真实补丁，没有改变已有接口。' if 'if (!items.length)' in raw else '未收到补丁'
            else:
                reply='已定位到 compat.ts 中的 first 函数。'
        if getattr(self.server,'team',False):
            raw_text=encode(list(blocks(msg.get('input',msg.get('messages',[])))))
            if '讨论主题' in raw_text:
                if '当前发言者 B' in raw_text and '/messages' in self.path:
                    reply='建议保留旧接口，并给新增字段提供默认值。'
                elif '建议保留旧接口' in raw_text:
                    reply='双方同意保留旧接口，新增字段使用默认值。\n[LEGATO_END]'
                else:reply='建议保留现有客户端的读取逻辑。请 B 检查兼容性。'
            elif '先单独解释兼容性测试' in raw_text:reply='独立追问完成'
            elif '分别独立给出' in raw_text:
                reply='### 渐进迁移方案\\n\\n'.replace('\\n','\n') + ('先固定边界条件，再验证新旧调用方式都能得到一致的返回值。' * 12)
            elif '分别实现空数组' in raw_text:
                fusion='融合给定方案' in raw_text
                claude='/messages' in self.path
                new=('return items.length > 0 ? items[0] : undefined;' if fusion else
                     'return items.at(0);' if claude else 'if (!items.length) return undefined;\n  return items[0];')
                tool=(('mcp__legato__' if claude else '')+'legato_edit',{'path':'compat.ts','old':'return items[0];','new':new})
                reply='已保留显式判断和原返回类型，空数组会返回 `undefined`。' if fusion else ('用 `at(0)` 直接读取首项。空数组返回 `undefined`，需要支持 ES2022。' if claude else '增加显式的空数组保护。保持原有索引访问方式，旧客户端也能使用。')
        self.server.offered=[x.get('name','') for x in msg.get('tools',[])]
        if self.path.split('?')[0].endswith('/responses'):
            self.server.payload=msg.get('input',[])
            rows=list(blocks(self.server.payload))
            self.server.requests.append(('codex',rows))
            if self.server.delay:
                self.server.started.set();self.server.release.wait(12)
            item={'type':'message','id':'msg_L2','role':'assistant','status':'completed','content':[{'type':'output_text','text':marks[3],'annotations':[]}]}
            if reply:item['content'][0]['text']=reply
            if tool and self.server.guard_prompt in encode(rows):
                self.server.offered=[x.get('name','') for x in msg.get('tools',[])]
                self.server.request_paths=[x.get('name') for x in msg.get('tools',[]) if 'request_user_input' in encode(x)]
                results=[x for x in msg['input'] if x.get('type')=='function_call_output']
                if not results:
                    item={'type':'function_call','id':'fc_fixture','call_id':'call_qa','name':tool[0],'arguments':encode(tool[1]),'status':'completed'}
                    if len(tool)>2:item["namespace"]=tool[2]
                else:self.server.tool_result=results
            events=[('response.created',{'response':{'id':'resp_L2','status':'in_progress','output':[]}}),
                    ('response.output_item.added',{'output_index':0,'item':dict(item,status='in_progress',content=[])}),
                    ('response.output_text.delta',{'item_id':'msg_L2','output_index':0,'content_index':0,'delta':reply or marks[3]}),
                    ('response.output_item.done',{'output_index':0,'item':item}),
                    ('response.completed',{'response':{'id':'resp_L2','status':'completed','output':[item]}})]
            if item['type']=='function_call':
                events.pop(2);events[1][1]['item']=dict(item,status='in_progress',arguments='')
        elif '/messages' in self.path:
            if self.server.failure:
                status,detail=self.server.failure
                return self.reply(encode({'type':'error','error':{'type':'authentication_error','message':detail}}),status=status)
            self.server.payload=msg['messages']
            rows=list(blocks(self.server.payload))
            self.server.requests.append(('claude',rows))
            fixing=self.server.fix and '修复第二个问题' in encode(rows)
            finish='end_turn'
            content={'type':'text','text':marks[1] if marks[4] not in encode(rows) else '收到第二项。'}
            if self.server.fix:content['text']='在 `first()` 中增加了空数组判断，原有调用方式保持不变。'
            if fixing:content['text']='已补上空数组测试，保留旧接口。'
            if reply:content['text']=reply
            start={'type':'text','text':''}
            delta={'type':'text_delta','text':content['text']}
            call='toolu_legato2' if fixing else 'toolu_legato1'
            if tool and self.server.guard_prompt in encode(rows) and not any('tool_result' in encode(x) and call in encode(x) for x in msg['messages']):
                obj=(self.server.tool[0],{'path':'compat.test.ts','old':'','new':"import { first } from './compat';\nimport assert from 'node:assert/strict';\nassert.equal(first([]), undefined);\n"}) if fixing else tool
                finish='tool_use'
                content={'type':'tool_use','id':call,'name':obj[0],'input':obj[1]}
                start=dict(content,input={});delta={'type':'input_json_delta','partial_json':encode(obj[1])}
            if self.server.tool and self.server.guard_prompt in encode(rows) and finish=='end_turn':
                self.server.tool_result=[v for m in msg['messages'] if isinstance(m.get('content'),list) for v in m['content'] if v.get('type')=='tool_result']
            obj={'id':'msg_'+uuid.uuid4().hex,'type':'message','role':'assistant','model':msg['model'],'content':[],'stop_reason':None,'stop_sequence':None,'usage':{'input_tokens':101,'output_tokens':1}}
            if not msg.get('stream'):return self.reply(encode(dict(obj,content=[content],stop_reason=finish)))
            events=[('message_start',{'message':obj}),('content_block_start',{'index':0,'content_block':start}),('content_block_delta',{'index':0,'delta':delta}),
                    ('content_block_stop',{'index':0}),('message_delta',{'delta':{'stop_reason':finish,'stop_sequence':None},'usage':{'output_tokens':23}}),('message_stop',{})]
        else:return self.send_error(404)
        self.reply(''.join('event: '+e+'\ndata: '+encode(dict(d,type=e))+'\n\n' for e,d in events),'text/event-stream')
def fixture():
    server=http.server.ThreadingHTTPServer(('127.0.0.1',0),Handler)
    server.upgrades=0
    server.requests=[];server.tool=None;server.tool_result=None;server.failure=None;server.guard_prompt=''
    server.fix=False;server.delay=False;server.started=threading.Event();server.release=threading.Event()
    threading.Thread(target=server.serve_forever,daemon=True).start()
    return server
def claude_env(port):
    return {'ANTHROPIC_BASE_URL':f'http://127.0.0.1:{port}','ANTHROPIC_API_KEY':'local-fixture-only','ANTHROPIC_MODEL':'claude-sonnet-4-6'}
def codex_args(port):
    return ['-c','model_provider="fixture"','-c','model_providers.fixture.name="LegatoFixture"','-c',f'model_providers.fixture.base_url="http://127.0.0.1:{port}/v1"','-c','model_providers.fixture.wire_api="responses"','-c','model="gpt-5.4"','app-server']
