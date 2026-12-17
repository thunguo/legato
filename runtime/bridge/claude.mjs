// Private JSONL link. stdin carries one dispatch plus answers; stdout carries events only.
import {z} from 'zod'
import { query, createSdkMcpServer, tool } from '@anthropic-ai/claude-agent-sdk'
import { createInterface } from 'node:readline'
import { stdin, stdout } from 'node:process'
import { randomUUID } from 'node:crypto'
import { once } from 'node:events'

const lines = createInterface({input: stdin, crlfDelay: Infinity})
const controller = new AbortController()
let id, stream, reason, model, used, releaseCatalog
const pending = new Map()
const emit = (type, data = {}) => stdout.write(JSON.stringify({v: 1, id, type, ...data}) + '\n')
const denied = () => ({behavior: 'deny', message: 'Only questions are enabled in this session.'})
function stop() {
  for (const release of pending.values()) release(null)
  pending.clear()
  controller.abort()
}
lines.on('close', stop)
const boot = once(lines, 'line')
emit('ready',{node:process.version})
try {
  const [raw] = await boot
  const start = JSON.parse(raw)
  if (start.v !== 1 || start.type !== 'start' || !start.id) throw Error('bad request')
  id = start.id
  lines.on('line', line => {
    let answer
    try { answer = JSON.parse(line) } catch { stop(); return }
    if (answer.v !== 1 || answer.type !== 'answer' || answer.id !== id) return
    pending.get(answer.key)?.(answer.answer)
    pending.delete(answer.key)
  })

  const specs = start.specs || []
  const allowedTools = specs.map(s=>'mcp__legato__'+s.name)
  const tools = specs.map(s=>tool(s.name,s.description,
    Object.fromEntries(s.inputSchema.required.map(k=>[k,z.string()])),
    async args=>{
      const key=randomUUID()
      const result=await new Promise(resolve=>{
        pending.set(key,resolve)
        emit('tool',{key,name:s.name,args})
      })
      return {content:[{type:'text',text:result?.text || '(empty)'}],isError:!result?.ok}
    }))
  const files=start.nativeRead ? (start.nativeWrite ? ['Read','Edit','Write'] : ['Read']) : []
  const matcher='^('+files.join('|')+')$'
  const before=async event=>{
    const key=event.tool_use_id
    const result=await new Promise(resolve=>{
      pending.set(key,resolve)
      emit('fileBegin',{key,name:event.tool_name,input:event.tool_input})
    })
    return {hookSpecificOutput:{hookEventName:'PreToolUse',permissionDecision:result?.ok?'allow':'deny',
      permissionDecisionReason:result?.message||'Legato project permissions'}}
  }
  const after=async event=>{
    const body=event.tool_name==='Read' ? event.tool_response?.file?.content : ''
    emit('fileEnd',{key:event.tool_use_id,ok:event.hook_event_name==='PostToolUse',
      body:typeof body==='string'?body.slice(0,65536):''})
    return {}
  }
  async function canUseTool(name, input, options) {
    if (name === 'TodoWrite' || allowedTools.includes(name)) return {behavior:'allow',updatedInput:input}
    if (name !== 'AskUserQuestion' || !input.questions?.length) return denied()
    const key = randomUUID()
    const fields = input.questions.map((q, i) => ({
      id: String(i + 1), question: q.question, options: q.options,
      multi: Boolean(q.multiSelect), free: true,
    }))
    const result = await new Promise(resolve => {
      pending.set(key, resolve)
      options.signal.addEventListener('abort', () => {
        if (pending.delete(key)) emit('withdrawn', {key})
        resolve(null)
      }, {once: true})
      emit('question', { key, fields })
    })
    if (!result) return denied()
    const answers = Object.fromEntries(fields.map(q => [q.question, result[q.id].join(', ')]))
    return {behavior:'allow', updatedInput:{...input,answers}}
  }

  if(start.catalog){
    // An empty iterator ends the SDK's control channel immediately after
    // initialize. Keep it open for get_usage without submitting a message.
    const done=new Promise(resolve=>{releaseCatalog=resolve})
    stream=query({prompt:(async function*(){await done})(), options:{
      pathToClaudeCodeExecutable:start.cli, tools:[],settingSources:['user'],persistSession:false,
      strictMcpConfig:true,extraArgs:{'safe-mode':null},abortController:controller
    }})
    const models=await stream.supportedModels()
    emit('catalog',{models:models.map(m=>({id:m.value,title:m.displayName,isDefault:m.value==="default",
      releaseDate:m.releaseDate,levels:m.supportedEffortLevels||[],defaultEffort:m.defaultEffortLevel??m.defaultEffort}))})
    // Deliver the catalog first. Older CLIs and non-subscription accounts may
    // not support the optional /usage control request.
    if(start.quota){
      const windows=[]
      try {
        const usage=await stream.usage_EXPERIMENTAL_MAY_CHANGE_DO_NOT_RELY_ON_THIS_API_YET?.({skipBehaviors:true})
        const limits=usage?.rate_limits_available && usage.rate_limits
        const add=(row,minutes,group='')=>{
          const used=row?.utilization
          if(!Number.isFinite(used)||used<0)return
          const when=Date.parse(row.resets_at)
          windows.push({minutes,group,remaining:Math.max(0,Math.round(100-used)),
            reset:Number.isFinite(when)?Math.floor(when/1000):null})
        }
        if(limits){
          add(limits.five_hour,300)
          add(limits.seven_day,10080)
          add(limits.seven_day_oauth_apps,10080,'OAuth 应用')
          add(limits.seven_day_opus,10080,'Opus')
          add(limits.seven_day_sonnet,10080,'Sonnet')
          if(limits.extra_usage?.is_enabled===true)add(limits.extra_usage,0,'额外用量')
          for(const row of limits.model_scoped??[]){
            if(typeof row.display_name==='string'&&row.display_name.trim())add(row,10080,row.display_name)
          }
        }
      } catch { /* Optional in this SDK version. */ }
      emit('quota',{windows})
    }
  } else {
  stream = query({
    prompt: (async function* () {
      yield {type:'user', session_id:id, message:{role:'user',content:start.images?.length?[{type:'text',text:start.prompt},...start.images]:start.prompt},parent_tool_use_id:null}
    })(),
    options: {
      pathToClaudeCodeExecutable:start.cli, cwd:process.cwd(), abortController:controller,
      systemPrompt:{type:'preset', preset:'claude_code',append:start.instructions||''},
      ...(start.resume ? {resume:id} : {sessionId:id}),
      ...(start.model ? {model:start.model} : {}),
      ...(start.effort ? {effort:start.effort} : {}),
      ...(tools.length ? {allowedTools,mcpServers:{legato:createSdkMcpServer({name:'legato',tools,alwaysLoad:true,timeout:1800000})}} : {}),
      tools:['AskUserQuestion','TodoWrite',...files],
      ...(files.length ? {hooks:{PreToolUse:[{matcher,hooks:[before]}],
        PostToolUse:[{matcher,hooks:[after]}],PostToolUseFailure:[{matcher,hooks:[after]}]}} : {}),
      canUseTool, permissionMode:'default',
      // On Claude Code 2.1.328, --restricted and empty sources both hide user OAuth.
      // Keep project settings and customizations out, and route project actions through the Runtime.
      settingSources:['user'], strictMcpConfig:true, extraArgs:{'safe-mode':null},
      persistSession:true, includePartialMessages:true,
    }
  })
  for await (const msg of stream) {
    if (msg.type === 'system' && msg.subtype === 'init') {
      if (msg.session_id !== id) throw Error('wrong session')
      model=msg.model
      emit('accepted')
    }
    if (msg.type === 'stream_event' && msg.event.delta?.type === 'text_delta') {
      emit('delta', {text:msg.event.delta.text})
    }
    if (msg.type === 'assistant' && Array.isArray(msg.message?.content)) {
      for (const block of msg.message.content) {
        if (block.type === 'tool_use' && block.name === 'TodoWrite' && Array.isArray(block.input?.todos)) {
          emit('plan', {steps:block.input.todos.map(x=>({step:x.content,status:x.status==='in_progress'?'inProgress':x.status}))})
        }
      }
    }
    if (msg.type==='assistant' && msg.message?.usage) {
      const u=msg.message.usage
      used=(u.input_tokens||0)+(u.output_tokens||0)+(u.cache_creation_input_tokens||0)+(u.cache_read_input_tokens||0)
      model=msg.message.model||model
    }
    if (msg.type === 'assistant' && msg.error) {
      // Some endpoints label a depleted balance as an authentication error (403).
      // Send only the category to the runtime, never the provider's full error.
      const quota = msg.message?.content?.some(block => block.type === 'text'
        && /额度不足|余额不足|insufficient (?:quota|credits|balance)|credit balance is too low/i.test(block.text))
      if (quota || ['billing_error','account_on_hold','rate_limit'].includes(msg.error)) reason = 'quota'
      else if (['authentication_failed','oauth_org_not_allowed','verification_required'].includes(msg.error)) reason = 'auth'
      else if (msg.error === 'model_not_found') reason = 'model'
    }
    if (msg.type !== 'result') continue
    if (msg.session_id !== id || msg.is_error || msg.subtype !== 'success') throw Error('no result')
    emit('done', {text:msg.result,usage:msg.usage,model,used,window:msg.modelUsage?.[model]?.contextWindow})
    break
  }
  }
} catch {
  emit('error', {reason})
  process.exitCode = 1
} finally {
  releaseCatalog?.()
  stream?.close()
  lines.close()
  stdin.destroy()
}

