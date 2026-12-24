import {appendOrderedGrid,planPaneDrop,fitsSplit,rebalanceInsertedAxis,type SplitLayout,type DropEdge} from './splitLayout.ts';
export const PLACEMENT_PREVIEW='__pending_native_ssh_actor__';
export const SFTP_PROFILE_DRAG_MIME='application/x-tac-sftp-profile';
export function orderWithNewSsh(base:readonly string[],actorId:string):string[]|null{
 if(!actorId||actorId===PLACEMENT_PREVIEW||new Set(base).size!==base.length||base.includes('ssh:'+actorId))return null;
 const ssh=base.filter(k=>k.startsWith('ssh:')),rest=base.filter(k=>!k.startsWith('ssh:'));return [...ssh,'ssh:'+actorId,...rest]
}
export function sameKeyOrder(a:readonly string[],b:readonly string[]){return a.length===b.length&&a.every((k,i)=>k===b[i])}
export function placementTopology(split:SplitLayout|null,target:string,actor:string,edge:DropEdge,width:number,height:number):SplitLayout|null{
  const p=planPaneDrop(split,target,actor,target,edge);if(!p.ok)return null;if(fitsSplit(p.layout,width,height))return p.layout;
 if(!split||split.ids.includes(actor))return null;const balanced=rebalanceInsertedAxis(p.layout,actor,edge==='left'||edge==='right'?'row':'column');return fitsSplit(balanced,width,height)?balanced:null
}

/** Clone fill is distinct from saved profile creation/move and never mutates a prior manual tree. */
export function cloneFillTopology(base:SplitLayout|null,active:string|null,target:string,actor:string,edge:DropEdge,width:number,height:number):SplitLayout|null{
 if(!active||!target||!actor||base&&!base.ids.includes(active)||!base&&target!==active||base&&!base.ids.includes(target))return null;
 if(base&&!base.gridFill)return placementTopology(base,target,actor,edge,width,height);
 const grid=appendOrderedGrid(base,target,actor);if(grid&&fitsSplit(grid,width,height))return grid;
 // A narrow initial viewport may deliberately start with vertical manual topology;
 // never reset an established group or silently choose a different location.
 return !base&&width<264&&height>=172?placementTopology(null,target,actor,'bottom',width,height):null
}
export function nextClonePlacement(base:SplitLayout|null,active:string|null,width:number,height:number):{target:string;edge:DropEdge}|null{
 if(!active)return null;if(!base){const edge:DropEdge=width>=264?'right':'bottom';return cloneFillTopology(null,active,active,PLACEMENT_PREVIEW,edge,width,height)?{target:active,edge}:null}
 if(!base.ids.includes(active))return null;
 if(base.gridFill)return cloneFillTopology(base,active,active,PLACEMENT_PREVIEW,'right',width,height)?{target:active,edge:'right'}:null;
 for(const target of [active,...base.ids.filter(id=>id!==active)])for(const edge of ['right','bottom','left','top'] as const)if(cloneFillTopology(base,active,target,PLACEMENT_PREVIEW,edge,width,height))return{target,edge};
 return null
}