// Simulated SDK. Never opens a project, starts a tool, or makes a network request.
import { createInterface } from 'node:readline'
import { stdout, stdin } from 'node:process'

const jobs = new Map()
let generation
function emit(message) {
  stdout.write(JSON.stringify({ v: 1, generation, ...message }) + '\n')
}

for await (const line of createInterface({ input: stdin, crlfDelay: Infinity })) {
  const m = JSON.parse(line)
  if (m.v !== 1 || !m.generation) throw Error('invalid protocol')
  if (m.type === 'hello' && !generation) {
    generation = m.generation
    emit({ type: 'ready', capabilities: ['approval', 'cancel'] })
    continue
  }
  if (!generation || m.generation !== generation) throw Error('wrong connection')
  const attempt = m.attempt
  if (!attempt) throw Error('missing attempt')
  if (m.type === 'start' && !jobs.has(attempt)) {
    jobs.set(attempt, 'waiting')
    emit({ type: 'accepted', attempt })
    emit({ type: 'delta', attempt, text: m.text })
    // Two different tools are allowed to reuse a request ID in different attempts.
    emit({ type: 'approval', attempt, request: 'r1', operation: 'write-preview' })
  } else if (m.type === 'answer' && jobs.get(attempt) === 'waiting' &&
             m.request === 'r1' && typeof m.allow === 'boolean') {
    jobs.set(attempt, 'closed')
    if (process.argv[2] === 'disconnect') process.exit(0) // Receipt may be lost after execution.
    emit({ type: 'answered', attempt, request: m.request })
    emit({ type: 'finished', attempt, status: m.allow ? 'completed' : 'declined' })
  } else if (m.type === 'cancel' && jobs.get(attempt) === 'waiting') {
    jobs.set(attempt, 'closed')
    emit({ type: 'finished', attempt, status: 'cancelled' })
  } else {
    throw Error('unexpected message')
  }
}

