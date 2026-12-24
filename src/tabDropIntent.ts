export type DropRect={left:number;top:number;right:number;bottom:number};
export type DropPoint={clientX:number;clientY:number};
export const TEAROFF_MARGIN=12;
const contains=(p:DropPoint,r:DropRect,m=0)=>p.clientX>=r.left-m&&p.clientX<=r.right+m&&p.clientY>=r.top-m&&p.clientY<=r.bottom+m;
export function tearoffTarget(r:DropRect):DropRect|null{
 const w=r.right-r.left,h=r.bottom-r.top;if(w<200||h<32)return null;
 const x=(r.left+r.right)/2,y=(r.top+r.bottom)/2;
 return{left:x-76,right:x+76,top:y-14,bottom:y+14}
}
export function dropIntent(p:DropPoint,workspace:DropRect,strip:DropRect,target:DropRect|null):'strip'|'detach'|'workspace'|'none'{
 if(!Number.isFinite(p.clientX)||!Number.isFinite(p.clientY))return'none';
 if(contains(p,strip))return'strip';
 if(!contains(p,workspace,TEAROFF_MARGIN))return'detach';
 if(target&&contains(p,target))return'detach';
 return contains(p,workspace)?'workspace':'none';
}
