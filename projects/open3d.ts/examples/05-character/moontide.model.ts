/** Moontide. Local millimetres, +Y up and +Z facing the lens. */
import { Project, build, type Command, type JointDeclaration, type Clip, type Vec3 as V, type RenderOptions } from '@wae/open-3d'
import { mkdirSync, writeFileSync, readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import assert from 'node:assert/strict'

const palette = {
    porcelain:'#fff1e8',rose:'#f1a4ad',lip:'#a45568',lash:'#35253f',pearl:'#fffaff',shadow:'#b3a1d3',
    silver:'#dcd8f5',glacier:'#9995ca',amethyst:'#7655b1',cyan:'#bce9ff',gold:'#e6b77c',
    ivory:'#fff0cf',indigo:'#393358',blue:'#645a9a',night:'#212238',sky:'#858bce',
}
type Ink=keyof typeof palette
type Primitive=Extract<Command,{kind:'add-boxy'|'add-profile-grid'|'add-tube'|'add-ellipsoid'|'add-ruled-patch'|'add-strand'|'add-bezier-tube'|'add-mesh'}>
type Key=readonly [number,number,number,number]
const turns=Array.from({length:40},(_,i)=>Math.PI*i/20)
const sides=[-1,1]
function compose(n:number){
    const parts: {shape:Primitive, ink:Ink, bone:string, at?:V}[]=[]
    const joints:JointDeclaration[]=[]
    const edits:Command[]=[]
    const clips:Clip[]=[]
    let bone='root'
    function joint(name:string,head:V,tail:V,parent?:string,up:V=[0,0,1]){
        joints.push({name,head,tail,parent,up})
        bone=name
    }
    joint('root',[0,0,0],[0,120,0])
    function add(shape:Primitive,ink:Ink,at?:V){
        const id=parts.length
        parts.push({shape,ink,bone,at})
        return id
    }
    const oval=(name:string,c:Ink,center:V,radii:V)=>add({kind:'add-ellipsoid',name,center,radii,rows:12,columns:24},c)
    const box=(name:string,c:Ink,at:V,size:V)=>add({kind:'add-boxy',name,size},c,at)
    const tube=(name:string,c:Ink,path:Key[],aspect=1,up:V=[0,0,1])=>add({kind:'add-tube',name,points:path.map(([x,y,z])=>[x,y,z]),radii:path.map(k=>k[3]),sides:12,aspect,up},c)
    function curve(name:string,c:Ink,r:number,end:number,p0:V,p1:V,p2:V,p3:V,aspect=1){
        const steps=16
        return add({kind:'add-bezier-tube',name,p0,p1,p2,p3,steps,sides:10,aspect,up:[0,0,1],radii:Array.from({length:steps+1},(_,i)=>r+(end-r)*i/steps)},c)
    }
    type Arc=[V,V,V,V]
    // Hair and drapery are bounded by two independent cubic outlines.
    function panel(name:string,c:Ink,a:Arc,b:Arc,billow:V){
        for(const flip of [false,true]){
            add({kind:'add-ruled-patch',name:name+(flip?'.lining':''),leading:[{points:a,weight:1}],
                trailing:[{points:b,weight:1}],rows:24,columns:8,billow,flip},c)
        }
    }
    const profile=(name:string,c:Ink,keys:Key[])=>add({kind:'add-profile-grid',name,profile:keys.map(([y,rx,rz,zc])=>({y,rx,rz,zc})),angles:turns,rows:32,caps:true,capOffset:1,orient:true},c)
    function pendant(name:string,x:number,y:number,z:number,k:number){
        const stone=(scale:number,d:number,c:Ink)=>{
            const r=k*scale
            add({kind:'add-mesh',name:name+c,positions:[[x,y+1.7*r,z+d],[x+r,y,z+d],[x,y-1.7*r,z+d],[x-r,y,z+d],[x,y,z+d+.55*r],[x,y,z+d-.55*r]],faces:[[0,4,1],[1,4,2],[2,4,3],[3,4,0],[0,1,5],[1,2,5],[2,3,5],[3,0,5]]},c)
        }
        stone(1,0,'gold');stone(.72,k*.39,'amethyst')
    }
    function knot(name:string,x:number,y:number,z:number,r:number){
        for(let a=0;a<6;a++){
            const ang=a*Math.PI/3
            const point=(t:number,d:number,h:number):V=>[x+Math.cos(t+ang)*r*d,y+Math.sin(t+ang)*r*d,z+h]
            curve(name+a,'ivory',r*.132,r*.105,point(0,.23,0),point(-.45,1.25,2),point(.84,1.16,2),point(1.27,.4,0))
        }
        oval(name+'-gem','amethyst',[x,y,z+3],[r*.23,r*.23,r*.2])
    }
    function animate(name:string,tracks:[string,V,number][],length=48){
        clips.push({name,length,loopMode:'repeat',tracks:tracks.map(([joint,axis,degrees])=>({joint,keys:[{at:0,axis,degrees:0},{at:length/2,axis,degrees},{at:length,axis,degrees:0}]}))})
    }
    function face(){
        joint('neck',[0,1350,0],[0,1500,0],'root')
        const shell=profile('face','porcelain',[[1383,5,9,50],[1395,32,32,32],[1416,60,53,15],[1444,80,72,5],[1480,91,84,0],[1520,95,88,-3],[1560,87,82,-4],[1590,65,60,-6],[1612,10,16,-3]])
        edits.push({kind:'sculpt-field',definition:shell,fields:[
            {center:[0,1444,78],sigma:[6,7,29],displacement:[0,0,9]},
            {center:[0,1462,83],sigma:[6,15,25],displacement:[0,0,3]},
            {center:[34,1469,74],sigma:[21,13,17],displacement:[0,0,-3],symmetry:'mirror-x'}]})
        const eyes:number[]=[]
        for(const s of sides){
            const v=(x:number,y:number,z:number):V=>[s*x,y,z]
            const tag=(label:string)=>label+(s===1?'.L':'.R')
            const eye=(name:string,c:Ink,x:number,y:number,z:number,w:number,h:number,d:number)=>eyes.push(oval(tag(name),c,v(x,y,z),[w,h,d]))
            eye('sclera','pearl',35,1467,73,22,12,7.5)
            eye('iris-ring','lash',33,1467,80,11.8,12,2.3)
            eye('iris','amethyst',33,1466,81,10.2,10.6,2.2)
            eye('halo','shadow',33,1462,82,8.4,5.5,1.45)
            eye('star','pearl',33+s*5,1465,84.2,1.15,1.25,.65)
            eye('pupil','indigo',33,1469,82.7,5.4,7.4,1.4)
            eye('glint','pearl',33-s*4.5,1473,84.1,2.8,2.6,1.4)
            eye('reflection','cyan',35,1460,83,4.1,1.7,.9)
            eyes.push(curve(tag('lower-lid'),'lip',.28,.68,v(25,1457,79),v(35,1451,80),v(48,1455,77),v(53,1463,72)))
            eyes.push(curve(tag('lash-tip'),'lash',1.4,.12,v(50,1476,80),v(55,1474,80),v(60,1474,77),v(66,1478,70)))
            curve(tag('crease'),'rose',.75,.26,v(19,1482,84),v(28,1487,84),v(44,1487,78),v(51,1483,74))
            eyes.push(curve(tag('lash'),'lash',1.1,3.1,v(12,1470,82),v(19,1484,87),v(42,1481,88),v(56,1475,76)))
            eyes.push(tube(tag('winged-lash'),'lash',[[s*47,1478,81,2.6],[s*55,1476,77,3],[s*64,1483,69,.35]]))
            curve(tag('brow'),'blue',1.45,.5,v(17,1494,85),v(28,1499,84),v(47,1498,77),v(59,1491,70))
            tube(tag('ear'),'porcelain',[[s*79,1453,2,15],[s*107,1468,0,11],[s*151,1483,-7,.7]],.5)
            tube(tag('ear-fold'),'rose',[[s*93,1459,12,5],[s*123,1473,6,2],[s*140,1479,-2,.45]])
            const ridge:Key[]=[[s*72,1553,-2,26],[s*98,1580,-5,23],[s*108,1610,-11,19],[s*106,1644,-18,14],[s*98,1670,-20,8],[s*83,1693,-18,.9]]
            tube(tag('horn'),'silver',ridge)
            for(let j=1;j<=4;j++){
                const [x,y,z,r]=ridge[j]
                tube(tag('ridge'+j),'glacier',[[x,y-4,z,r+1],[x,y,z,r+3],[x,y+4,z,r]])
            }
        }
        const mouth=curve('lips','lip',1.1,1.1,[-12,1425,71],[-5,1421,73],[6,1421,73],[12,1425,71])
        oval('lower-lip','rose',[0,1419,70],[4,.75,1])
        if(n===3||n===8){
            for(const definition of eyes)edits.push({kind:'morph-field-add',definition,name:'close',fields:[
                {center:[0,1479,78],sigma:[500,8,500],displacement:[0,-10,0]},
                {center:[0,1455,78],sigma:[500,8,500],displacement:[0,10,0]}]})
            edits.push({kind:'morph-field-add',definition:mouth,name:'smile',fields:[{center:[10,1424,71],sigma:[4,8,8],symmetry:'mirror-x',displacement:[0,4,0]}]})
            clips.push({name:'blink',length:24,tracks:[],morphs:[...eyes.map(definition=>({definition,morph:'close',keys:[{at:0,weight:0},{at:10,weight:0},{at:12,weight:1},{at:15,weight:0},{at:24,weight:0}]})),{definition:mouth,morph:'smile',keys:[{at:0,weight:0},{at:12,weight:1},{at:24,weight:0}]}]})
        }
        profile('crown','pearl',[[1508,100,96,-4],[1542,103,101,-6],[1587,83,82,-4],[1613,43,48,0],[1620,8,10,-3]])
        curve('ahoge','pearl',3,.6,[0,1612,12],[-21,1650,9],[15,1680,23],[36,1643,31])
        // Under-fringe follows the brow. Its tips tuck behind the parted locks.
        panel('under-fringe','silver',[[-86,1499,61],[-48,1520,101],[44,1527,107],[89,1498,62]],
            [[-87,1557,46],[-63,1640,68],[52,1640,62],[87,1557,43]],[0,0,10])
        const bangs:[Arc,Arc][]=[
            [[[-12,1616,28],[-96,1596,51],[-118,1512,76],[-78,1430,84]],[[-6,1615,30],[-42,1596,112],[-87,1507,96],[-78,1430,84]]],
            [[[-15,1616,28],[-72,1584,94],[-98,1508,83],[-53,1468,82]],[[-5,1615,32],[-30,1582,113],[-61,1520,103],[-53,1468,82]]],
            [[[4,1615,27],[83,1595,76],[120,1519,61],[76,1434,88]],[[12,1612,30],[43,1571,117],[82,1516,88],[76,1434,88]]],
            [[[-2,1616,31],[66,1613,87],[89,1509,86],[57,1481,86]],[[1,1617,30],[-10,1555,122],[49,1513,115],[57,1481,86]]],
            [[[-13,1614,34],[-66,1567,102],[-62,1507,105],[-17,1481,104]],[[4,1614,36],[-22,1570,119],[-49,1517,107],[-17,1481,104]]],
            [[[-6,1617,31],[-48,1561,101],[-25,1500,118],[11,1483,103]],[[6,1616,30],[13,1562,123],[-8,1523,114],[11,1483,103]]],
            [[[0,1616,32],[-15,1569,115],[5,1503,121],[48,1494,95]],[[2,1616,35],[42,1587,101],[30,1532,106],[48,1494,95]]]
        ]
        bangs.forEach(([a,b],i)=>{
            panel('fringe'+i,i===1||i===3?'silver':'pearl',a,b,[0,2,9])
            curve('edge'+i,'glacier',.89,.32,...a)
            curve('filament'+i,'silver',1,.25,...b)
        })
        curve('flyaway','pearl',1.8,.2,[-6,1611,37],[-53,1557,154],[-17,1508,126],[27,1477,109])
        curve('flyawayR','pearl',1.4,.2,[3,1616,24],[86,1618,93],[119,1513,92],[78,1461,111])
        for(const s of sides){
            const bust=n===3||n===6
            for(let i=0;i<4;i++){
                const tip=bust?1260-15*i:1040-45*i
                curve('temple'+s+'-'+i,i%2?'silver':'pearl',20,.9,[s*(50+i*6),1575,52-i*19],[s*(135+i*4),1487,64-i*23],[s*(48+(bust?23:52)*i),1350,92-i*52],[s*(100+(bust?15:38)*i),tip,109-i*79],.66)
            }
            for(let i=0;i<6;i++){
                const end=n===3||n===6?1200:725
                curve('tress'+s+'-'+i,i%3?'silver':'shadow',34,1.2,[s*(12+13*i),1544,-66],[s*(15+(bust?19:35)*i),1377,-171],[s*(75+(bust?14:53)*i),end+170,-267+i*24],[s*(15+i*(bust?17:32)),end+i*34,-137],.71)
            }
        }
        for(const s of sides){
            const long=n===5||n===8
            panel('sweep'+s,'silver',[[s*52,1592,43],[s*198,1414,59],[s*16,1389,131],[s*132,1230,134]],
                [[s*40,1593,52],[s*161,1473,97],[s*9,1330,156],[s*132,1230,134]],[0,0,12])
            curve('lock-edge'+s,'glacier',1,.2,[s*40,1593,52],[s*161,1473,97],[s*9,1330,156],[s*132,1230,134])
            curve('loose'+s,'pearl',1.8,.4,[s*70,1571,51],[s*187,1459,101],[s*20,1360,146],[s*90,1295,147])
            for(let i=0;i<5;i++){
                const v=(x:number,y:number,z:number):V=>[s*x,y,z]
                const y=long?812+i*30:1210+i*18
                curve('curl'+s+'-'+i,i%2?'pearl':'silver',26,1.8,v(51+i*8,1530,-74),v(90+i*(long?33:15),1370,-92),v(35+i*(long?49:18),y+102,-214),v(98+i*(long?26:12),y,-163),.84)
            }
            curve('sidelock'+s,'pearl',13,.6,[92*s,1541,53],[143*s,1450,88],[48*s,1355,123],[99*s,1263,124],.63)
            curve('wisp'+s,'silver',4,.6,[91*s,1520,49],[158*s,1421,11],[127*s,1378,86],[172*s,1412,60])
            curve('fine'+s,'pearl',2,.3,[81*s,1542,54],[111*s,1407,137],[64*s,1301,122],[139*s,1291,105])
        }
        knot('hairpin',99,1499,121,26)
        tube('chain','gold',[[104,1486,123,1.5],[115,1430,116,1],[116,1394,114,1.2]])
        pendant('drop',116,1396,114,7)
    }
    function costume(full:boolean){
        bone='root'
        const main=n===5?'blue':'pearl'
        profile('neckline','porcelain',[[1250,59,55,0],[1320,51,41,1],[1360,38,36,1],[1425,37,35,1]])
        profile('collar',main,[[1314,63,54,0],[1338,45,41,0],[1360,42,39,0],[1367,45,41,0]])
        profile('piping','gold',[[1363,45,41,0],[1366,46,42,0],[1368,45,41,0]])
        profile('shoulders','porcelain',[[1190,120,70,-4],[1250,159,71,0],[1287,147,64,1],[1316,72,48,2],[1324,50,42,1]])
        profile('bodice',main,[[full?829:1150,full?158:123,97,0],[full?1000:1164,full?108:132,91,8],[1182,139,108,15],[1220,128,102,16],[1287,87,73,5],[1330,53,55,0]])
        pendant('choker',0,1332,55,13)
        for(let i=0;i<(full?5:4);i++) pendant('gems'+i,0,1282-i*35,[82,107,121,124,115][i],i%2?6:9)
        for(const s of sides){
            curve('collar-edge'+s,'glacier',2,1,[0,1312,64],[s*16,1339,59],[s*42,1344,25],[s*45,1366,3])
            curve('yoke'+s,'glacier',1.7,.8,[0,1254,106],[s*69,1271,92],[s*67,1305,40],[s*43,1328,32])
            if(full){
                curve('filigree'+s,'shadow',1.4,.65,[s*7,1143,123],[s*95,1146,108],[s*117,1168,97],[s*128,1203,53])
                curve('drape'+s,'silver',2.7,.7,[s*3,1108,117],[s*86,1121,108],[s*118,1139,73],[s*132,1190,52])
            }
            curve('edging'+s,'gold',3,1.6,[s*45,1326,31],[s*82,1270,62],[s*142,1253,72],[s*137,1182,4])
            if(!full){
                tube('cap'+s,'silver',[[s*128,1261,0,42],[s*149,1200,1,46],[s*155,1150,1,37]])
                continue
            }
            joint('arm'+s,[s*142,1267,0],[s*210,974,16],'root')
            tube('arm'+s,'porcelain',[[s*129,1260,0,42],[s*166,1200,12,46],[s*203,1035,16,34],[s*213,973,20,31]])
            tube('cuff'+s,'glacier',[[s*168,1189,9,48],[s*178,1151,11,49]])
            knot('pin'+s,s*179,1175,56,19)
            joint('forearm'+s,[s*213,975,20],[s*322,781,84],'arm'+s)
            tube('wrist'+s,'porcelain',[[s*212,983,20,31],[s*240,924,41,38],[s*320,790,80,22],[s*338,762,85,24]])
            tube('bracelet'+s,'gold',[[s*313,806,76,27],[s*322,789,81,26]])
            oval('palm'+s,'porcelain',[s*343,752,90],[24,41,15])
            for(let i=0;i<5;i++)tube('finger'+s+'.'+i,'porcelain',[[s*(324+9*i),742+i*3,95,6],[s*(329+10*i),711+i*3,101,5.5],[s*(338+i*10),692+Math.abs(2-i)*9,98,3.5]])
            bone='arm'+s
            tube('sleeve'+s,main,[[s*176,1157,11,47],[s*206,1034,14,63],[s*223,966,9,91],[s*248,879,2,99],[s*244,839,-10,116]],.91)
            const outer:Arc=[[s*317,892,13],[s*276,635,26],[s*558,416,-112],[s*414,207,-96]]
            const ridge:Arc=[[s*258,880,96],[s*216,657,81],[s*442,474,9],[s*414,207,-96]]
            const lining:Arc=[[s*162,872,38],[s*144,551,-3],[s*336,396,-88],[s*414,207,-96]]
            panel('sleeve-fall'+s,main,outer,ridge,[s*37,0,42])
            panel('sleeve-return'+s,'silver',ridge,lining,[-s*28,0,-22])
            curve('selvedge'+s,'gold',3,1,...outer)
            curve('crease'+s,'glacier',2,.5,...ridge)
            curve('trim'+s,'gold',3,2,[s*182,1155,60],[s*194,1025,91],[s*264,934,108],[s*246,838,98])
            bone='root'
            curve('bodice-seam'+s,'glacier',1.5,1.1,[s*101,1191,95],[s*115,1093,61],[s*59,1009,79],[s*141,868,64])
            curve('belt-strand'+s,'shadow',1.6,1.6,[s*7,798,125],[s*49,765,136],[s*118,799,106],[s*155,855,67])
            curve('tie'+s,'gold',1.7,1,[s*153,848,78],[s*198,788,60],[s*171,726,65],[s*186,682,70])
            pendant('tie-drop'+s,s*186,681,70,10)
            knot('hip'+s,s*146,872,63,34)
            curve('waist'+s,'gold',3,3,[0,811,122],[s*51,818,121],[s*116,822,99],[s*151,875,68])
            pendant('tassel'+s,s*153,797,92,11)
            tube('chain'+s,'gold',[[s*147,850,82,2.4],[s*153,797,91,1.7]])
        }
        if(!full)return
        profile('train',main,[[32,356,274,-85],[77,320,230,-74],[253,252,180,-55],[490,188,144,-27],[712,167,119,-6],[856,161,106,-3]])
        for(let i=0;i<16;i++){
            const pleat=(angle:number,depth:number,end:number):Arc=>{
                const x=Math.sin(angle),z=Math.cos(angle)
                return [[155*x,846,104*z-3],[180*x,692,128*z-4],
                    [(170+depth)*x,242,(140+depth)*z-49],[(360+depth)*x,end,(280+depth)*z-85]]
            }
            const a=pleat(i*Math.PI/8,4,33),b=pleat((i+0.5)*Math.PI/8,49,12),c=pleat((i+1)*Math.PI/8,4,33)
            panel('flute'+i,main,a,b,[0,0,0])
            panel('flute-return'+i,n===5?'indigo':'silver',b,c,[0,0,0])
            curve('fold'+i,'shadow',1.1,1.7,...a)
            const [x,y,z]=b[3]
            tube('hem'+i,'gold',[[...a[3],3],[x,y,z,3],[...c[3],3]])
        }
        pendant('belt',0,813,129,15)
        for(const s of sides)oval('shoe'+s,'blue',[s*91,31,69],[45,30,95])
    }
    function wings(){
        for(const s of sides){
            joint('wing'+s,[s*75,1175,-110],[s*317,1290,-202],'root')
            const v=(x:number,y:number,z:number):V=>[x*s,y,z]
            const root=v(74,1175,-112),wrist=v(333,1340,-169)
            tube('spar'+s,'silver',[[s*74,1175,-112,20],[s*221,1197,-168,19],[s*333,1340,-169,15],[s*302,1390,-160,.9]])
            const ends=[v(101,1065,-125),v(234,1095,-173),v(368,1077,-208),v(481,1061,-200),v(615,924,-145)]
            for(let j=0;j<4;j++){
                const a=ends[j],b=ends[j+1]
                const low:[V,V,V,V]=[a,[a[0]+s*20,a[1]+105,a[2]],[b[0]-s*32,b[1]+96,b[2]],b]
                const start:V=j===0?root:v(332+j*.6,1340,-169)
                const end:V=v(332+(j+1)*.6,1340,-169)
                const fan:[V,V,V,V]=j===0?[root,v(204,1160,-124),v(230,1185,-170),end]:
                    [start,v(332+j*.6+.2,1340,-169),v(332+j*.6+.4,1340,-169),end]
                for(const back of [false,true]){
                    const reverse=(points:[V,V,V,V]):[V,V,V,V]=>back?
                        points.map(([x,y,z]):V=>[x,y,z-1]) as [V,V,V,V]:points
                    add({kind:'add-ruled-patch',name:'membrane'+s+'.'+j+(back?'.back':''),
                        leading:[{points:reverse(fan),weight:1}],trailing:[{points:reverse(low),weight:1}],
                        rows:18,columns:16,billow:[0,0,-17],flip:(s<0)!==back},j%2?'shadow':'glacier')
                }
                curve('ray'+s+'.'+j,'pearl',9,1.5,wrist,v(334+(Math.abs(b[0])-334)*.33,1340+(b[1]-1340)*.33,-172),v(334+(Math.abs(b[0])-334)*.67,1340+(b[1]-1340)*.67,b[2]),b)
                curve('scallop'+s+'.'+j,'blue',2,1,...low)
            }
            knot('wingKnot'+s,s*331,1346,-151,17)
        }
    }
    function tail(){
        joint('tail',[0,883,-114],[290,719,-317],'root')
        tube('tail','silver',[[0,882,-104,80],[200,776,-281,86],[362,624,-341,79],[460,459,-340,64],[497,299,-300,53],[479,208,-226,39],[416,151,-116,28],[304,119,42,15],[245,182,199,1]])
        for(let i=0;i<7;i++){
            const [x,y,z]=[[184,790,-282],[257,728,-313],[332,663,-330],[394,579,-339],[438,498,-341],[475,410,-322],[491,317,-301]][i]
            tube('spine'+i,'glacier',[[x+38,y+29,z,29-i*2],[x+108-i*4,y+59,z,1]])
        }
    }
    if(n===1){
        // Gilded music case. The lid and its brass inlay share a hinge.
        box('velvet','blue',[0,-72,104],[300,20,204])
        for(const s of sides){
            box('side'+s,'indigo',[s*143,-34,104],[16,77,205])
            box('rail'+s,'gold',[s*143,4,104],[17,7,205])
            box('wall'+s,'indigo',[0,-34,105+s*94],[285,77,16])
            box('lip'+s,'gold',[0,4,105+s*94],[288,7,17])
            for(const z of [12,197]){
                box('edge'+s+z,'gold',[s*144,-35,z],[17,82,18])
                oval('foot'+s+z,'gold',[s*127,-84,z],[11,12,11])
            }
        }
        knot('lock',0,-29,212,26)
        oval('orb','amethyst',[0,-24,103],[44,42,44])
        joint('hinge',[0,7,0],[0,50,0],'root')
        box('lid','indigo',[0,19,104],[300,24,204])
        for(const s of sides)box('inlay'+s,'gold',[s*129,32,100],[6,4,180])
        oval('moon','ivory',[0,32,100],[55,4,55])
        oval('eclipse','indigo',[19,34,100],[46,4,46])
        animate('open',[['hinge',[1,0,0],-81]])
    }else if(n===2){
        profile('base','indigo',[[-55,114,114,0],[-45,123,123,0],[0,110,110,0],[36,57,57,0]])
        tube('collar','gold',[[0,-19,0,119],[0,-9,0,117]])
        joint('humerus',[0,0,0],[0,300,0],'root')
        for(const y of [35,254])tube('race'+y,'gold',[[0,y,0,46],[0,y+14,0,46]])
        tube('shell','silver',[[0,50,0,45],[0,128,0,49],[0,241,0,36],[0,255,0,43]])
        tube('spindle','night',[[0,263,0,25],[0,324,0,25]])
        joint('radius',[0,300,0],[0,566,0],'humerus')
        oval('bearing','indigo',[0,300,0],[56,56,56])
        for(const s of sides){
            oval('ring'+s,'gold',[0,300,s*47],[34,34,12])
            oval('bolt'+s,'cyan',[0,300,s*55],[21,21,10])
            tube('claw'+s,'gold',[[s*14,524,0,12],[s*42,570,0,9],[s*30,601,0,3]])
        }
        tube('forearm','silver',[[0,334,0,32],[0,360,0,43],[0,452,0,26],[0,523,0,28]])
        tube('band','indigo',[[0,495,0,31],[0,521,0,31]])
        oval('crystal','amethyst',[0,577,0],[26,28,26])
        animate('bend',[['humerus',[0,0,1],-23],['radius',[0,0,1],94]])
    }else if(n===4||n===7){
        wings()
        if(n===4){
            tail()
            bone='root'
            tube('tail-mount','blue',[[0,1101,-124,62],[0,1000,-130,54],[0,887,-114,78]])
            tube('tail-band','gold',[[0,939,-127,76],[0,918,-128,78]])
        }
        bone='root'
        oval('heart','blue',[0,1155,-122],[108,134,53])
        knot('seal',0,1155,-57,85)
        pendant('point',0,1047,-57,29)
        animate('fold',[['wing1',[0,1,0],41],['wing-1',[0,1,0],-41],...(n===4?[['tail',[0,0,1],16] as [string,V,number]]:[])])
    }else{
        const full=n===5||n===8
        face();costume(full)
        if(full){
            wings();tail()
            animate(n===5?'wave':'idle',[['neck',[0,1,0],-18],['arm1',[0,0,1],n===5?37:7],['wing1',[0,1,0],15],['wing-1',[0,1,0],-15],['tail',[0,0,1],8]],96)
            if(n===5)clips.push({name:'hop',length:24,tracks:[],translations:[{joint:'root',keys:[{at:0,offset:[0,0,0]},{at:12,offset:[0,90,0]},{at:24,offset:[0,0,0]}]}]})
        }else animate('turn',[['neck',[0,1,0],27]])
    }
    const commands:Command[]=[]
    const mat=Object.keys(palette) as Ink[]
    for(const name of mat) commands.push({kind:'add-material',name,color:palette[name]})
    commands.push({kind:'skeleton-set',joints})
    parts.forEach(({shape,at,ink,bone},definition)=>{
        const joint=joints.findIndex(j=>j.name===bone)
        const {head,tail}=joints[joint]
        commands.push(shape,{kind:'place',name:shape.name,definition,transform:{translation:at??[0,0,0]}},
            {kind:'assign-material',definition,by:{kind:'bounds',min:[-5000,-5000,-5000],max:[5000,5000,5000]},slot:mat.indexOf(ink)+1},
            {kind:'auto-weights',definition,segments:[{joint,head,tail}],bias:1,power:2})
    })
    commands.push(...edits,...clips.map(clip=>({kind:'clip-add' as const,clip})))
    const project=Project.create()
    project.edit(commands)
    return {project,clips,parts}
}

export function present(n:number,example:string,stem:string){
    const out=resolve(process.argv[2]??'out')
    mkdirSync(out,{recursive:true})
    const {project,clips,parts}=compose(n)
    const file=stem+'.json'
    writeFileSync(resolve(out,file),project.save())
    const copy=Project.open(readFileSync(resolve(out,file),'utf8'))
    const doc=copy.current()
    assert.equal(doc.summary().counts.visibleObjects,parts.length)
    const renders=[]
    const [cy,height]=[[0,0],[45,534],[270,790],[1479,478],[765,1730],[845,1820],[1420,622],[1150,1240],[845,1820]][n]
    const shots:[string,number,number,number,number,number,number][]=[
        ['front',0,0,cy,height,n===7?1280:900,n===7?760:1060],
        ['three-quarter',.56,.05,cy,height,900,1060],
        ['back',Math.PI,0,cy,height,900,1060],
        ['action',0,0,cy,height,900,1060],
    ]
    if(n===5||n===8)shots.push(['portrait',.12,.025,1448,544,900,1060],['profile',Math.PI/2,0,cy,height,900,1060])
    if(n===7)for(const shot of shots){shot[5]=1280;shot[6]=760;shot[4]=860}
    if(n===1||n===2)for(const shot of shots){shot[1]+=.45;shot[2]=.47}
    for(const [label,yaw,pitch,y,size,width,h] of shots){
        const active=label==='action'
        const clip=clips.find(c=>c.name==='idle')??clips[0]
        const target:V=[0,y,n===1?95:0]
        const camera={eye:[Math.sin(yaw)*4400,y+4400*pitch,Math.cos(yaw)*4400] as V,target,projection:{kind:'orthographic' as const,verticalSize:size}}
        const options:RenderOptions={camera,width,height:h,shade:{background:[48,48,76],ambient:.74,light:[-.3,.6,.8]},passes:['material','toon'],...(active?{clip:{name:clip.name,frame:clip.length/2}}:{})}
        const image=doc.render(options)
        assert.ok(image.coveredPixels>0)
        for(const pass of ['material','toon'] as const){
            const png=label+'-'+pass+'.png'
            writeFileSync(resolve(out,png),image.png(pass))
            renders.push({file:png,pass,camera,revision:doc.revision,width,height:h,options})
        }
    }
    const glb=doc.exportGlb({generator:'Moontide',fps:24,clips:clips.map(c=>c.name)})
    writeFileSync(resolve(out,stem+'.glb'),glb)
    const report={example,native:build(),objects:parts.length,renders,files:[file,stem+'.glb'],revision:doc.revision}
    writeFileSync(resolve(out,'report.json'),JSON.stringify(report,null,2))
    console.log(example,parts.length,doc.summary().counts.joints,glb.length)
    project.close();copy.close()
}
