export type UtilityBox={left:number;top:number;width:number;height:number};
const margin=(extent:number)=>Math.min(8,Math.max(0,(extent-1)/2));
export function clampUtilityBox(box:UtilityBox,vw:number,vh:number):UtilityBox{
 const mx=margin(vw),my=margin(vh),width=Math.max(1,Math.min(box.width,vw-2*mx)),height=Math.max(1,Math.min(box.height,vh-2*my));
 return {left:Math.max(mx,Math.min(box.left,vw-width-mx)),top:Math.max(my,Math.min(box.top,vh-height-my)),width,height};
}
export function movedUtilityBox(box:UtilityBox,dx:number,dy:number,vw:number,vh:number):UtilityBox{return clampUtilityBox({...box,left:box.left+dx,top:box.top+dy},vw,vh)}
export function maximizedUtilityBox(vw:number,vh:number):UtilityBox{const mx=margin(vw),my=margin(vh);return {left:mx,top:my,width:Math.max(1,vw-2*mx),height:Math.max(1,vh-2*my)}}