//! Cards that ngspice reads as they are written. The unit tests check that they pass and how they are read here, and
//! `tests/installed_ngspice.rs` checks that an installed ngspice reads the same.

/// What stands after `.subckt`: the subcircuit `s` with the ports `a` and `b`, and if there is a parameter `w`, it is 2.
pub const SUBCIRCUITS: [&str; 56] = [
    "s a b",
    "s\ta\t b ",
    "s a, b",
    "s a ,b",
    "s a , b",
    "s ,a b,",
    "s a,, b",
    "s (a b)",
    "s ( a b )",
    "s ( ,a b )",
    "s (a),b",
    "s a (b)",
    "s (a , b)",
    "s a,(b)",
    "s \"a\" b",
    "s \"a\",\"b\"",
    "s a\n+ b",
    "s\n+a\n+\n* a comment\n+ b",
    "s a b ; c",
    "s a b;c d",
    "s a b // c",
    "s a b//c",
    "s a b $ c",
    "s a b,$ c",
    "s a ; c k=1\n+ b $ d",
    "s a b w=2",
    "S A B W=2",
    "s a b w = 2",
    "s a b\tw= 2 k=3",
    "s a b\n+ w\n+ =2",
    "s a b k=1\n+ w=2",
    "s a b ,w=2",
    "s a b, w=2",
    "s (a b) w=2",
    "s a b params:",
    "s a b params: w=2",
    "s a b PARAMS: w=2",
    "s a b params:w=2",
    "s a b,params: w=2",
    "s (a b)params: w=2",
    "s a b k=1 params: w=2",
    "s a b w=2 params:",
    "s a b w={1 + 1}",
    "s a b w='1 + 1'",
    "s a b w={1\n+ + 1} k=3",
    "s a b w=1+1",
    "s a b w=(1+1)",
    "s a b w=max(1,2)",
    "s a b w={max(1, 2)}",
    "s a b w='2==1 ? 3 : 2'",
    "s a b w=2*(k) k=1",
    "s a b w=\"2\"",
    "s a b \"w\"=2",
    "s a b w=2,k=3",
    "s a b w=2 ,k=3",
    "s a b w={2}k=3",
];

/// Instances of the subcircuit `s` on the nets `p` and `q`. If there is a parameter `w`, it is 2.
pub const INSTANCES: [&str; 42] = [
    "X1 p q s",
    "x1\tP\tQ\tS ",
    "X1 p,q s",
    "X1 p , q s",
    "X1 p,,q s",
    "X1 p,q, s",
    "X1,p q s",
    "X1 (p q) s",
    "X1 (p,q) s",
    "X1 (p) (q) s",
    "X1 (p),(q) s",
    "X1 ( p q ) s",
    "X1 p (q) s",
    "X1 p,(q) s",
    "X1 (p,q ) s",
    "X1 (p, q ) , s",
    "X1 \"p\" q s",
    "X1 p q / s",
    "X1 p\n+ q\n+ s",
    "X1 p q s ; c",
    "X1 p q s $ c",
    "X1 p q s//c",
    "X1 p q s w=2",
    "X1 p q s w = 2",
    "X1 p q s\n+ w\n+ = 2",
    "X1 (p q) s w=2",
    "X1 p q s params:",
    "X1 p q s params: w=2",
    "X1 p q s params:w=2",
    "X1 p q s w=2 params: k=3",
    "X1 p q s k=3 params:w=2",
    "X1 p q s params:w=2 params: k=3",
    "X1 p q s params: k=3 , params: w=2",
    "X1 p q s w=2 params:",
    "X1 p q s w=2 , k=3",
    "X1 p q s w='2'k=3",
    "X1 p q s k=3 w='1 + 1'",
    "X1 p q s w={1 + 1}",
    "X1 p q s w=(1 + 1)",
    "X1 p q s w=max(1, 2)",
    "X1 p q s w=1+1",
    "X1 p q s w=\"2\" m=1",
];

/// What stands after `.global`: the nets `a` and `b`.
pub const GLOBALS: [&str; 11] =
    ["a b", "A\tB ", "a , b", "( a b )", "\"a\" b", "\"a\",\"b\"", "a\n+ b", "a b ; c", "a b $ c", "a b//c", "a $ c\n+ b"];

/// What stands after `.ic` and `.nodeset`: 2 V on the net `a` and 3 V on `b`.
pub const VOLTAGES: [&str; 14] = [
    "v(a)=2 v(b)=3",
    "V(A)=2\tV(B)=3 ",
    "v(a)=2,v(b)=3",
    "v(a) = 2 , v(b) = 3",
    "v(a) 2 v(b) 3",
    "v (a)=2 v (b)=3",
    "v( a )=2 v( b )=3",
    "v(a)={1 + 1} v(b)='3'",
    "v(a)=(2) v(b)=3",
    "\"v(a)\"=2 v(b)=3",
    "v(\"a\")=2 v(b)=3",
    "v(a)=2\n+ v(b)=3",
    "v(a)=2 v(b)=3 ; v(c)",
    "v(a)=max(1, 2) v(b)=3",
];

/// A made-up file of models with the harmless forms that those of a foundry have. The resistor `rpoly` has 492 ohm in the
/// section `tt`, and 592 in `ss`.
pub const FOUNDRY: &str = "\
* Made up for this test. No numbers of a real process.
.lib tt
.param sheet = 48.2 $ ohm per square
.param mm_sw=0 skew = 'mm_sw * 2',
+ late=1 ; a comment with sheet=1 and (a bracket
.param
+ halved(x) = 'x / 2'
.func par(a, b) {a*b / (a + b)}
.func twice(x) {halved(x) * 4}
.options tnom=27
.global vsub! ; the substrate
.model dsub d is=1e-15 n=1 cjo = 1f
.if (mm_sw > 0)
.model nch.1 nmos (lmin=0.1u lmax=1u wmin=0.1u wmax=9u level=14 version=4.8.2 vth0='0.4 + skew'
* with a note between the lines
$ another one (it's not closed
  // and a third
+ toxe=4n)
.else
.model nch.1 nmos (lmin=0.1u lmax=1u wmin=0.1u wmax=9u level=14 version=4.8.2 vth0=0.4 toxe=4n)
.endif
* The cells of both corners.
.subckt rpoly (r0, r1 , b) w = 1u l=10u  $ the drawn size
+ params: mult = 1 dw=0,
* the contacts are at both ends
*
+ rcon = 'par(20, 20)' ; in ohm
.param weff = {w - 2*dw}
+ body='sheet * l / (weff * mult)'
Rbody r0 mid r={body}
.subckt contact a b params: rc=1
R1 a b {twice(rc) / 2}
.ends
Xhead mid r1 / contact rc=rcon // one for both
Xsub ( b, r1 ) well area='w * l' $ pj = 1
Cend r1 b 1f
.ends rpoly
.SUBCKT Well B N area=1p pj={2 *
+ (1u + 1u)} PARAMS: m=1
D1 b n dsub
Rsub n vsub! 1g
.ENDS
.subckt nch_1 d g s
+ b
+ w=1u l=0.18u nf=1 as=0 ad='w * 0.5u' m=1
M1 d g s b nch w='w / nf' l=l m={nf}
.ends nch_1 ; the end
.subckt dummy
.ends dummy
.subckt tie gnd! gnd
R1 gnd! gnd 1
.ends tie
.endl tt
.lib SS
.param sheet = 58.2 $ ohm per square
.param mm_sw=0 skew = 'mm_sw * 2',
+ late=1 ; a comment with sheet=1 and (a bracket
.param
+ halved(x) = 'x / 2'
.func par(a, b) {a*b / (a + b)}
.func twice(x) {halved(x) * 4}
.options tnom=27
.global vsub! ; the substrate
.model dsub d is=1e-15 n=1 cjo = 1f
.if (mm_sw > 0)
.model nch.1 nmos (lmin=0.1u lmax=1u wmin=0.1u wmax=9u level=14 version=4.8.2 vth0='0.4 + skew'
* with a note between the lines
$ another one (it's not closed
  // and a third
+ toxe=4n)
.else
.model nch.1 nmos (lmin=0.1u lmax=1u wmin=0.1u wmax=9u level=14 version=4.8.2 vth0=0.4 toxe=4n)
.endif
* The cells of both corners.
.subckt rpoly (r0, r1 , b) w = 1u l=10u  $ the drawn size
+ params: mult = 1 dw=0,
* the contacts are at both ends
*
+ rcon = 'par(20, 20)' ; in ohm
.param weff = {w - 2*dw}
+ body='sheet * l / (weff * mult)'
Rbody r0 mid r={body}
.subckt contact a b params: rc=1
R1 a b {twice(rc) / 2}
.ends
Xhead mid r1 / contact rc=rcon // one for both
Xsub ( b, r1 ) well area='w * l' $ pj = 1
Cend r1 b 1f
.ends rpoly
.SUBCKT Well B N area=1p pj={2 *
+ (1u + 1u)} PARAMS: m=1
D1 b n dsub
Rsub n vsub! 1g
.ENDS
.subckt nch_1 d g s
+ b
+ w=1u l=0.18u nf=1 as=0 ad='w * 0.5u' m=1
M1 d g s b nch w='w / nf' l=l m={nf}
.ends nch_1 ; the end
.subckt dummy
.ends dummy
.subckt tie gnd! gnd
R1 gnd! gnd 1
.ends tie
.endl SS
";
