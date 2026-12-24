// B07.04 visual-only, pure reducer (no DOM, timeout, IPC, audio, notifications or polling).
export const BELL_INTERVAL_MS=600;
export const BELL_CUE_MS=180;
export type BellContext={enabled:boolean;main:boolean;ownerProven:boolean;activeSelected:boolean;visible:boolean;stateActive:boolean;documentVisible:boolean;windowFocused:boolean;instanceId:string};
export type BellCue={instanceId:string;token:number;until:number};
export type BellGate={lastAccepted:number|null;nextToken:number;cue:BellCue|null};
export const newBellGate=():BellGate=>({lastAccepted:null,nextToken:1,cue:null});
const clock=(n:number)=>Number.isFinite(n)&&n>=0&&n<=Number.MAX_SAFE_INTEGER-BELL_INTERVAL_MS;
function legal(ctx:BellContext){return ctx.enabled===true&&ctx.main===true&&ctx.ownerProven===true&&ctx.activeSelected===true&&ctx.visible===true&&ctx.stateActive===true&&ctx.documentVisible===true&&ctx.windowFocused===true&&typeof ctx.instanceId==='string'&&ctx.instanceId.length>0&&ctx.instanceId.length<=128}
const expiry=(gate:BellGate,now:number)=>gate.cue&&(!clock(now)||now>=gate.cue.until||gate.lastAccepted!==null&&now<gate.lastAccepted)?{...gate,cue:null}:gate;
/** Called with monotonic performance.now(). One global gate per main workbench. Drop, never queue. */
export function acceptBell(state:BellGate,ctx:BellContext,now:number):{gate:BellGate;accepted:BellCue|null}{
 let gate=expiry(state,now);
 if(!clock(now)||!legal(ctx)||gate.lastAccepted!==null&&(now<gate.lastAccepted||now-gate.lastAccepted<BELL_INTERVAL_MS)||!Number.isSafeInteger(gate.nextToken)||gate.nextToken<1||gate.nextToken===Number.MAX_SAFE_INTEGER)return{gate,accepted:null};
 const cue={instanceId:ctx.instanceId,token:gate.nextToken,until:now+BELL_CUE_MS};
 gate={lastAccepted:now,nextToken:gate.nextToken+1,cue};return{gate,accepted:cue};
}
/** Called synchronously on lifecycle/focus/visibility/capture/selection state changes. A foreign instance cannot clear the active instance's cue. */
export function reconcileBell(state:BellGate,ctx:BellContext,now:number):BellGate{
 const gate=expiry(state,now);return gate.cue?.instanceId===ctx.instanceId&&!legal(ctx)?{...gate,cue:null}:gate;
}
/** Explicit unmount/owner revoke for exact instance. Preserve cooldown across lifecycle changes. */
export function clearBell(state:BellGate,instanceId:string):BellGate{return state.cue?.instanceId===instanceId?{...state,cue:null}:state}
/** Timer completion may clear only the exact current token. Never extends a cue. */
export function finishBell(state:BellGate,instanceId:string,token:number,now:number):BellGate{
 if(state.cue?.instanceId!==instanceId||state.cue.token!==token)return state;
 return expiry(state,now);
}
/** Rendering guard: stale cues never reappear even if a throttled timer has not fired. */
export function visibleBell(state:BellGate,ctx:BellContext,now:number):BellCue|null{
 const gate=expiry(state,now);return legal(ctx)&&gate.cue?.instanceId===ctx.instanceId?gate.cue:null;
}
