// Native output EOF can precede protected writer finish and terminal state.
// No synthetic closed/failed state. Continue bounded-rate native state polling.
export function pendingEofPlan(elapsedMs:number,alreadyNotified:boolean):{delay:number;notify:boolean}{
 const elapsed=Number.isFinite(elapsedMs)?Math.max(0,elapsedMs):0;
 return {delay:elapsed<3000?100:elapsed<15000?250:1000,notify:elapsed>=10000&&!alreadyNotified};
}
