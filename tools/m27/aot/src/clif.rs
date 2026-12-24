//! Experimental backend (`--backend cranelift`): each lifting unit becomes Cranelift IR built straight from the arm64
//! instruction, compiled to x86_64 in this process and written as one Mach-O object, instead of C text for clang.
//!
//! The contract with everything else is the C backend's: `U_<addr>(cpu_t *c, u32 e)` per unit, the register file in
//! `c`, flags passed through `c->nzcv` by units that touch them, bridges `B_<i>(c)` for imports, the runtime's entry
//! points, and the same exception check after every call (CEXC, aot_eh_unwind). Units use Cranelift's `tail` calling
//! convention, which for these two arguments is the SysV one plus tail calls, so C units and these call each other
//! freely. A unit with an instruction this backend does not lift yet goes to the C backend instead (per unit).
//!
//! Inside a unit, x0..x30, sp and NZCV live in SSA variables: loaded from `c` at entry and after each call, stored
//! back (only those written and not known to be unchanged) before each call and exit. Vector registers stay in `c`.

use crate::cfg::{Program, Resolved, Unit};
use crate::decode::{Addr, AtomOp, BarKind, Ext, ExcKind, FOp, IOp, Insn, LogOp, Mode, Sh, SP, ZR};
use crate::lift::Lifter;
use crate::macho::Macho;
use cranelift_codegen::control::ControlPlane;
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::types::*;
use cranelift_codegen::ir::{
    self, AbiParam, AtomicRmwOp, Block, ExtFuncData, ExternalName, FuncRef, GlobalValue, GlobalValueData, InstBuilder,
    MemFlagsData, Signature, StackSlotData, StackSlotKind, Type, UserExternalName, UserFuncName, Value,
};
use cranelift_codegen::isa::{CallConv, OwnedTargetIsa};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Switch, Variable};
use cranelift_module::{DataId, FuncId, Linkage, Module, ModuleReloc};
use cranelift_object::{ObjectBuilder, ObjectModule};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

// cpu_t field offsets (rt/aot.h)
const OFF_SP: i32 = 248;
const OFF_V: i32 = 256;
const OFF_TPIDR: i32 = 784;
const OFF_EXCL_ADDR: i32 = 792;
const OFF_EXCL_VAL: i32 = 800;
const OFF_EXCL_VAL2: i32 = 808;
const OFF_XWORDS: i32 = 816;
const OFF_NZCV: i32 = 848;

/// runtime functions lifted code calls (SysV): name, params, result
const RT: &[(&str, &[Type], Option<Type>)] = &[
    ("aot_icall", &[I64, I64], None),
    ("aot_icall_sret", &[I64, I64], None),
    ("aot_eh_unwind", &[I64, I64], Some(I32)),
    ("aot_bad_branch", &[I64, I64, I64], None),
    ("aot_fell", &[I64, I64], None),
    ("aot_brk", &[I64, I64, I32], None),
    ("aot_svc", &[I64], Some(I32)),
    ("aot_tsd_base", &[], Some(I64)),
    ("aot_cntvct", &[], Some(I64)),
    ("aot_cntfrq", &[], Some(I64)),
    ("aot_fpcr_get", &[I64], Some(I64)),
    ("aot_fpcr_set", &[I64, I64], None),
    ("aot_fpsr_get", &[I64], Some(I64)),
    ("aot_fpsr_set", &[I64, I64], None),
    ("aot_dczva", &[I64], None),
    ("aot_crc32", &[I32, I64, I32, I32], Some(I32)),
    ("aot_pacga", &[I64, I64], Some(I64)),
    ("aot_vinterp", &[I64, I32], None),
    ("aot_crypto", &[I64, I32, I32, I32, I32], None),
    ("aot_unsup", &[I64, I64, I32, I64], None),
    // Cranelift calls these itself for fma without FMA in the target, but through an absolute address
    ("fma", &[F64, F64, F64], Some(F64)),
    ("fmaf", &[F32, F32, F32], Some(F32)),
    ("aot_x_frecpe", &[I64, I32], Some(I64)),
    ("aot_x_frsqrte", &[I64, I32], Some(I64)),
    ("aot_x_h2f", &[I32], Some(F64)),
    ("aot_x_d2h", &[F64], Some(I32)),
    ("aot_x_jcvt", &[F64], Some(I64)),
    ("aot_x_cmpe", &[F64, F64], None),
];

/// runtime functions only Go programs' units call (declared only for them, so other objects stay as they were)
const GO_RT: &[(&str, &[Type], Option<Type>)] = &[("aot_go_after", &[I64, I64, I64], Some(I32)), ("aot_bad_resume", &[I64], None)];

fn rt_index(name: &str) -> usize {
    RT.iter().position(|r| r.0 == name).unwrap_or_else(|| RT.len() + GO_RT.iter().position(|r| r.0 == name).unwrap())
}

fn rt_entry(k: usize) -> (&'static str, &'static [Type], Option<Type>) {
    if k < RT.len() {
        RT[k]
    } else {
        GO_RT[k - RT.len()]
    }
}

/// What the threads that build functions need to name other symbols.
struct Names<'m> {
    /// for symbols only known while lifting (hinted bridges, entry stubs): declared under the lock
    module: &'m Mutex<ObjectModule>,
    typed: &'m (dyn Fn(&u64) -> bool + Sync),
    unit: Vec<FuncId>,
    bridge: Vec<FuncId>,
    rt: Vec<FuncId>,
    img: DataId,
    cp_zero: DataId,
}

pub struct Output {
    pub obj: Vec<u8>,
    /// units left to the C backend
    pub fallback: Vec<usize>,
    pub used_imports: BTreeSet<usize>,
    /// bridges for call sites with hints (lift.rs hinted_bridge), emitted by the C side as today
    pub hinted: BTreeSet<(usize, crate::bridge::Extra)>,
    /// instruction kind -> number of units that fell back because of it
    pub why: HashMap<String, usize>,
    pub insns_done: usize,
    pub insns_fallback: usize,
}

const TARGET: &str = "x86_64-apple-darwin";

fn isa(target: &str) -> Result<OwnedTargetIsa, String> {
    let mut f = settings::builder();
    f.set("opt_level", "speed").map_err(|e| e.to_string())?;
    // not PIC: Cranelift then reaches colocated symbols rip-relative instead of through the GOT
    f.set("is_pic", "false").map_err(|e| e.to_string())?;
    // Cranelift's x64 tail calls need a frame pointer in the function that makes them
    f.set("preserve_frame_pointers", "true").map_err(|e| e.to_string())?;
    f.set("enable_verifier", if std::env::var_os("M27AOT_CL_VERIFY").is_some() { "true" } else { "false" }).map_err(|e| e.to_string())?;
    let flags = settings::Flags::new(f);
    let mut b = cranelift_codegen::isa::lookup_by_name(target).map_err(|e| e.to_string())?;
    // what clang's x86_64-apple-macos14.0 target assumes (and -mcx16)
    for k in ["has_sse3", "has_ssse3", "has_sse41", "has_cmpxchg16b"] {
        b.enable(k).map_err(|e| format!("{k}: {e}"))?;
    }
    b.finish(flags).map_err(|e| e.to_string())
}

fn unit_sig() -> Signature {
    let mut s = Signature::new(CallConv::Tail);
    s.params.push(AbiParam::new(I64));
    s.params.push(AbiParam::new(I32));
    s
}

fn sysv_sig(params: &[Type], ret: Option<Type>) -> Signature {
    let mut s = Signature::new(CallConv::SystemV);
    s.params.extend(params.iter().map(|&t| AbiParam::new(t)));
    s.returns.extend(ret.map(AbiParam::new));
    s
}

/// Build the object for every unit this backend can lift; the rest is returned as fallback.
/// `proto`: the C lifter as main.rs configured it (call-site hints, entries without room); each thread lifts with a copy.
pub fn build(m: &Macho, p: &Program, jobs: usize, proto: &Lifter, typed: &(dyn Fn(&u64) -> bool + Sync)) -> Result<Output, String> {
    build_for(TARGET, m, p, jobs, proto, typed)
}

/// `target`: a test in callsites.rs runs the code on Linux, where the calling convention is the same.
pub(crate) fn build_for(target: &str, m: &Macho, p: &Program, jobs: usize, proto: &Lifter, typed: &(dyn Fn(&u64) -> bool + Sync)) -> Result<Output, String> {
    let isa = isa(target)?;
    let builder = ObjectBuilder::new(isa.clone(), "m27aot-clif", cranelift_module::default_libcall_names()).map_err(|e| e.to_string())?;
    let mut module = ObjectModule::new(builder);
    let usig = unit_sig();
    let unit: Vec<FuncId> = p
        .units
        .iter()
        .map(|u| module.declare_function(&format!("U_{:x}", u.entries[0]), Linkage::Export, &usig))
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let bsig = sysv_sig(&[I64], None);
    let bridge: Vec<FuncId> = (0..m.imports.len())
        .map(|i| module.declare_function(&format!("B_{i}"), Linkage::Import, &bsig))
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let rt: Vec<FuncId> = RT
        .iter()
        .chain(GO_RT.iter().filter(|_| p.go))
        .map(|(n, ps, r)| module.declare_function(n, Linkage::Import, &sysv_sig(ps, *r)))
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let img = module.declare_data("__aot_img", Linkage::Import, false, false).map_err(|e| e.to_string())?;
    let cp_zero = module.declare_data("aot_cp_zero", Linkage::Import, false, false).map_err(|e| e.to_string())?;
    let module = Mutex::new(module);
    let names = Names { module: &module, typed, unit, bridge, rt, img, cp_zero };

    // build and compile in parallel; define in the module (single-threaded) afterwards, in unit order
    let next = AtomicUsize::new(0);
    type Done = (usize, Result<(Vec<u8>, u32, Vec<ModuleReloc>), String>);
    let results: Mutex<Vec<Done>> = Mutex::new(vec![]);
    let used: Mutex<BTreeSet<usize>> = Mutex::new(BTreeSet::new());
    let hinted: Mutex<BTreeSet<(usize, crate::bridge::Extra)>> = Mutex::new(BTreeSet::new());
    let verbose = std::env::var_os("M27AOT_CL_LOG").is_some();
    std::thread::scope(|sc| {
        for _ in 0..jobs.max(1) {
            sc.spawn(|| {
                let mut lf = Lifter::new(m, p);
                lf.hints = proto.hints.clone();
                lf.wide = proto.wide.clone();
                lf.noroom = proto.noroom.clone();
                lf.refs = proto.refs.clone();
                let mut fbc = FunctionBuilderContext::new();
                let mut ctx = cranelift_codegen::Context::new();
                let mut mine = vec![];
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    if k >= p.units.len() {
                        break;
                    }
                    let u = &p.units[k];
                    let step = (p.units.len() / 100).max(1);
                    if k % step == 0 && crate::PROGRESS.load(Ordering::Relaxed) {
                        eprintln!("progress {k}/{}", p.units.len());
                    }
                    // a panic inside Cranelift costs one unit (it goes to C), not the run
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| lift_fn(&mut lf, &names, u, &mut fbc, isa.frontend_config()).and_then(|f| {
                        ctx.clear();
                        ctx.func = f;
                        let code = ctx
                            .compile(&*isa, &mut ControlPlane::default())
                            .map_err(|e| format!("codegen: {:?}", e.inner))?;
                        let bytes = code.code_buffer().to_vec();
                        let align = code.buffer.min_alignment.max(16);
                        let rs = code.buffer.relocs().to_vec();
                        let relocs: Vec<ModuleReloc> = rs.iter().map(|r| ModuleReloc::from_mach_reloc(r, &ctx.func, names.unit[k])).collect();
                        Ok((bytes, align, relocs))
                    })))
                    .unwrap_or_else(|_| {
                        fbc = FunctionBuilderContext::new();
                        ctx = cranelift_codegen::Context::new();
                        Err("panic".into())
                    });
                    if verbose {
                        if let Err(e) = &r {
                            eprintln!("m27aot-cl: U_{:x}: {e}", u.entries[0]);
                        }
                    }
                    mine.push((k, r));
                }
                results.lock().unwrap().extend(mine);
                used.lock().unwrap().extend(lf.used_imports.iter().copied());
                hinted.lock().unwrap().extend(lf.hinted.iter().copied());
            });
        }
    });
    let unit_ids = names.unit.clone();
    drop(names);
    let mut module = module.into_inner().unwrap();
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|r| r.0);
    let mut out = Output {
        obj: vec![],
        fallback: vec![],
        used_imports: used.into_inner().unwrap(),
        hinted: hinted.into_inner().unwrap(),
        why: HashMap::new(),
        insns_done: 0,
        insns_fallback: 0,
    };
    for (k, r) in results {
        match r {
            Ok((bytes, align, relocs)) => {
                module.define_function_bytes(unit_ids[k], align as u64, &bytes, &relocs).map_err(|e| e.to_string())?;
                out.insns_done += p.units[k].addrs.len();
            }
            Err(e) => {
                out.fallback.push(k);
                out.insns_fallback += p.units[k].addrs.len();
                let key = e.split(" at ").next().unwrap_or(&e).to_string();
                *out.why.entry(key).or_default() += 1;
            }
        }
    }
    out.obj = module.finish().emit().map_err(|e| e.to_string())?;
    Ok(out)
}

/// Lifting state of one unit.
struct Fx<'a, 'b, 'c> {
    lf: &'a mut Lifter<'c>,
    n: &'a Names<'a>,
    u: &'a Unit,
    b: FunctionBuilder<'b>,
    c: Value,
    /// x0..x30, sp
    x: [Variable; 32],
    /// N Z C V, each an i8 0/1
    f: [Variable; 4],
    /// the flags as c->nzcv holds them (N<<3|Z<<2|C<<1|V), kept next to the bits: joins pass this word along
    /// instead of the bits taken apart after a call and put back together for the next one
    fw: Variable,
    fl: bool,
    /// registers this unit may write: stored back before calls and exits
    wmask: u64,
    /// registers it did write (checked against wmask afterwards)
    wrote: u64,
    /// SSA mode: the vector registers loaded at entry (and after calls) and stored at exits, and the ones this lift used
    vread: u32,
    vwrite: u32,
    vread_seen: u32,
    vwrite_seen: u32,
    touched_flags: bool,
    /// values that are exactly what c holds for that register (loaded and not changed): no store needed
    clean: HashMap<Value, u8>,
    labels: HashMap<u64, Block>,
    /// one shared block per unwind key for call sites without a landing pad here
    unwind_blocks: HashMap<u64, Block>,
    /// the unit's one unwind exit (key as parameter) and its one return: each exit repeats the epilogue
    unwind_exit: Option<Block>,
    ret_block: Option<Block>,
    /// the flag values the last FLOAD produced: c->nzcv still holds them while they are current
    fclean: Option<[Value; 4]>,
    /// the flags were set since c->nzcv was last loaded or stored on this path (a join counts as set)
    fdirty: bool,
    /// EBB mode (default): register values cached in the current extended block, and which of them are unstored
    ebb: bool,
    cache: [Option<Value>; 32],
    /// vector registers: whole 128-bit values (I8X16), cached like x in EBB mode, SSA variables otherwise
    vcache: [Option<Value>; 32],
    vdirty: u32,
    vv: [Variable; 32],
    vclean: HashMap<Value, u8>,
    dirty: u32,
    /// the last flag-setting operation of the current block, for direct compares
    lazy: Option<Lazy>,
    funcs: HashMap<(u32, u32), FuncRef>,
    img_gv: Option<GlobalValue>,
    terminated: bool,
}

#[derive(Clone, Copy)]
enum Lazy {
    Sub(Value, Value, Value),
    Add(Value, Value, Value),
    Logic(Value),
}

/// cpu_t accesses: their own alias region (created first in every function, so index 0), which lets Cranelift
/// forward a stored register to a later load across guest memory stores
fn trusted() -> MemFlagsData {
    MemFlagsData::trusted().with_alias_region(Some(ir::AliasRegion::from_u32(0)))
}
fn guest() -> MemFlagsData {
    MemFlagsData::new()
}

type R<T> = Result<T, String>;

fn lift_fn(lf: &mut Lifter, n: &Names<'_>, u: &Unit, fbc: &mut FunctionBuilderContext, fc: cranelift_codegen::isa::TargetFrontendConfig) -> R<ir::Function> {
    // first try: what cfg says the unit writes, no flags. If the unit turned out to write more, or to use the
    // flags, once more with that known (the C backend decides the flags the same way)
    let mut wmask = 0u64;
    for &a in &u.addrs {
        let mut w = vec![];
        crate::cfg::writes(&lf.p.insns[&a].1, &mut w);
        for r in w {
            if (r as usize) < 32 && r != ZR || r == SP {
                wmask |= 1 << reg_slot(r);
            }
        }
        if matches!(lf.p.insns[&a].1, Insn::Bl { .. } | Insn::Blr { .. }) {
            wmask |= 1 << 30;
        }
    }
    let mut fl = false;
    // vector registers (SSA mode): the ones the unit reads (loaded at entry) and writes (stored at exits), found the same
    // way. All 32 were loaded and stored at every entry and exit, which made a small callback (a qsort comparator)
    // move half a kilobyte through memory per call.
    let (mut vread, mut vwrite) = (0u32, 0u32);
    for _ in 0..4 {
        let (f, wrote, touched, vr, vw) = lift_once(lf, n, u, fbc, wmask, fl, vread, vwrite, fc)?;
        if wrote & !wmask == 0 && touched == fl && vr & !vread == 0 && vw & !vwrite == 0 {
            return Ok(f);
        }
        wmask |= wrote;
        fl = touched;
        vread |= vr;
        vwrite |= vw;
    }
    Err("unstable register set".into())
}

fn reg_slot(r: u8) -> u32 {
    if r == SP {
        31
    } else {
        r as u32
    }
}

#[allow(clippy::too_many_arguments)]
fn lift_once(
    lf: &mut Lifter,
    n: &Names<'_>,
    u: &Unit,
    fbc: &mut FunctionBuilderContext,
    wmask: u64,
    fl: bool,
    vread: u32,
    vwrite: u32,
    fc: cranelift_codegen::isa::TargetFrontendConfig,
) -> R<(ir::Function, u64, bool, u32, u32)> {
    let mut func = ir::Function::with_name_signature(UserFuncName::user(0, u.entries[0] as u32), unit_sig());
    func.dfg.alias_regions.insert(ir::AliasRegionData { user_id: 1, description: "cpu".into() });
    let b = FunctionBuilder::new(&mut func, fbc);
    let unsup_before = (lf.unsup.clone(), lf.dead_unsup.clone());
    // SSA variables across the whole unit when it makes no calls (leaf loops stay in registers); with calls
    // the reloads after each call would meet in phis and spill, so registers live in c between extended blocks
    let ebb = match std::env::var("M27AOT_CL_MODE").as_deref() {
        Ok("ssa") => false,
        Ok("ebb") => true,
        _ => u.addrs.iter().any(|a| {
            matches!(lf.p.insns[a].1, Insn::Bl { .. } | Insn::Blr { .. } | Insn::Exc { .. } | Insn::VInterp { .. } | Insn::Crypto { .. })
        }),
    };
    let mut fx = Fx {
        lf,
        n,
        u,
        b,
        c: Value::from_u32(0),
        x: [Variable::from_u32(0); 32],
        f: [Variable::from_u32(0); 4],
        fw: Variable::from_u32(0),
        fl,
        wmask,
        wrote: 0,
        vread,
        vwrite,
        vread_seen: 0,
        vwrite_seen: 0,
        touched_flags: false,
        clean: HashMap::new(),
        labels: HashMap::new(),
        unwind_blocks: HashMap::new(),
        unwind_exit: None,
        ret_block: None,
        fclean: None,
        fdirty: true,
        // SSA variables across the whole unit when it makes no calls (leaf loops stay in registers); with calls
        // the reloads after each call would meet in phis and spill, so registers live in c between extended blocks
        ebb,
        cache: [None; 32],
        vcache: [None; 32],
        vdirty: 0,
        vv: [Variable::from_u32(0); 32],
        vclean: HashMap::new(),
        dirty: 0,
        lazy: None,
        funcs: HashMap::new(),
        img_gv: None,
        terminated: false,
    };
    let r = fx.body();
    let (wrote, touched, vr, vw) = (fx.wrote, fx.touched_flags, fx.vread_seen, fx.vwrite_seen);
    if r.is_err() {
        fx.lf.unsup = unsup_before.0;
        fx.lf.dead_unsup = unsup_before.1;
        drop(fx);
        // an abandoned builder leaves the context half used
        *fbc = FunctionBuilderContext::new();
        return Err(r.unwrap_err());
    }
    if let Some(blk) = fx.unwind_exit {
        fx.b.switch_to_block(blk);
        let k = fx.b.block_params(blk)[0];
        let c = fx.c;
        fx.rt("aot_eh_unwind", &[c, k]);
        fx.ret();
    }
    if let Some(blk) = fx.ret_block {
        fx.b.switch_to_block(blk);
        fx.b.ins().return_(&[]);
    }
    fx.b.seal_all_blocks();
    fx.b.finalize(fc);
    Ok((func, wrote, touched, vr, vw))
}

impl<'a, 'b, 'c> Fx<'a, 'b, 'c> {
    // ---- symbols

    fn fref(&mut self, ns: u32, idx: u32, sig: Signature) -> FuncRef {
        // a tail-call view of a SysV function is keyed apart (its signature says `tail`)
        let key = (ns + if sig.call_conv == CallConv::Tail && ns != 0 { 10 } else { 0 }, idx);
        if let Some(&f) = self.funcs.get(&key) {
            return f;
        }
        let id = match ns {
            0 => self.n.unit[idx as usize],
            1 => self.n.bridge[idx as usize],
            _ => self.n.rt[idx as usize],
        };
        let name = self.b.func.declare_imported_user_function(UserExternalName::new(0, id.as_u32()));
        let sig = self.b.import_signature(sig);
        let f = self.b.import_function(ExtFuncData { name: ExternalName::user(name), signature: sig, colocated: true, patchable: false });
        self.funcs.insert(key, f);
        f
    }
    /// `return f(args)` for a SysV function of integer arguments only, as clang's sibling call: with no stack
    /// arguments the `tail` convention is the same registers, and the native stack does not grow with each hop (a chain
    /// of `br xN` through aot_icall, or a tail call to an import, can run for ever)
    fn tail_sig(n: usize) -> Signature {
        let mut s = Signature::new(CallConv::Tail);
        s.params.extend((0..n).map(|_| AbiParam::new(I64)));
        s
    }
    fn tail_rt(&mut self, name: &str, args: &[Value]) {
        let k = rt_index(name);
        let f = self.fref(2, k as u32, Self::tail_sig(args.len()));
        self.b.ins().return_call(f, args);
        self.terminated = true;
    }
    fn tail_bridge(&mut self, i: usize) {
        if self.lf.m.imports[i].name == "__Unwind_Resume" {
            self.import_call(i);
            self.ret();
            return;
        }
        self.lf.used_imports.insert(i);
        let f = self.fref(1, i as u32, Self::tail_sig(1));
        self.b.ins().return_call(f, &[self.c]);
        self.terminated = true;
    }
    fn tail_named(&mut self, name: &str) {
        let id = self.n.module.lock().unwrap().declare_function(name, Linkage::Import, &sysv_sig(&[I64], None)).unwrap();
        let f = match self.funcs.get(&(13, id.as_u32())) {
            Some(&f) => f,
            None => {
                let uname = self.b.func.declare_imported_user_function(UserExternalName::new(0, id.as_u32()));
                let sig = self.b.import_signature(Self::tail_sig(1));
                let f = self.b.import_function(ExtFuncData { name: ExternalName::user(uname), signature: sig, colocated: true, patchable: false });
                self.funcs.insert((13, id.as_u32()), f);
                f
            }
        };
        self.b.ins().return_call(f, &[self.c]);
        self.terminated = true;
    }
    /// a symbol declared while lifting (named in the module under its lock), called or addressed colocated
    fn named_ref(&mut self, name: &str, sig: Signature) -> FuncRef {
        let id = self.n.module.lock().unwrap().declare_function(name, Linkage::Import, &sig).unwrap();
        if let Some(&f) = self.funcs.get(&(3, id.as_u32())) {
            return f;
        }
        let uname = self.b.func.declare_imported_user_function(UserExternalName::new(0, id.as_u32()));
        let sig = self.b.import_signature(sig);
        let f = self.b.import_function(ExtFuncData { name: ExternalName::user(uname), signature: sig, colocated: true, patchable: false });
        self.funcs.insert((3, id.as_u32()), f);
        f
    }
    fn call_bridge_named(&mut self, name: &str) {
        let f = self.named_ref(name, sysv_sig(&[I64], None));
        self.b.ins().call(f, &[self.c]);
    }
    /// lift.rs code_ref: the stub of an entry without room for a jump (E_/T_), or the arm address
    fn code_ref(&mut self, pc: u64) -> Option<Value> {
        let (t, noroom) = self.lf.code_target(pc)?;
        if !noroom {
            return Some(self.img(t));
        }
        let k = if (self.n.typed)(&t) { 'T' } else { 'E' };
        let f = self.named_ref(&format!("{k}_{t:x}"), sysv_sig(&[], None));
        Some(self.b.ins().func_addr(I64, f))
    }
    fn h2f(&mut self, r: u8) -> Value {
        let h = self.lane(r, 1, 0);
        let h = self.b.ins().uextend(I32, h);
        self.rt("aot_x_h2f", &[h]).unwrap()
    }
    fn unit_ref(&mut self, uid: usize) -> FuncRef {
        self.fref(0, uid as u32, unit_sig())
    }
    fn rt(&mut self, name: &str, args: &[Value]) -> Option<Value> {
        let k = rt_index(name);
        let (_, ps, r) = rt_entry(k);
        let f = self.fref(2, k as u32, sysv_sig(ps, r));
        let call = self.b.ins().call(f, args);
        self.b.inst_results(call).first().copied()
    }
    fn fma(&mut self, a: Value, b: Value, c: Value) -> Value {
        let f = if self.b.func.dfg.value_type(a) == F32 { "fmaf" } else { "fma" };
        self.rt(f, &[a, b, c]).unwrap()
    }
    fn data_addr(&mut self, id: DataId) -> Value {
        let name = self.b.func.declare_imported_user_function(UserExternalName::new(1, id.as_u32()));
        let gv = self.b.create_global_value(GlobalValueData::Symbol { name: ExternalName::user(name), offset: 0.into(), colocated: true, tls: false });
        self.b.ins().symbol_value(I64, gv)
    }
    fn img(&mut self, addr: u64) -> Value {
        let gv = match self.img_gv {
            Some(g) => g,
            None => {
                let name = self.b.func.declare_imported_user_function(UserExternalName::new(1, self.n.img.as_u32()));
                let g = self.b.create_global_value(GlobalValueData::Symbol { name: ExternalName::user(name), offset: 0.into(), colocated: true, tls: false });
                self.img_gv = Some(g);
                g
            }
        };
        let base = self.b.ins().symbol_value(I64, gv);
        let off = addr.wrapping_sub(self.lf.m.base) as i64;
        if off == 0 {
            base
        } else {
            self.b.ins().iadd_imm(base, off)
        }
    }

    // ---- registers

    fn iconst(&mut self, t: Type, v: i64) -> Value {
        self.b.ins().iconst(t, v)
    }
    fn x(&mut self, r: u8) -> Value {
        match r {
            ZR => self.iconst(I64, 0),
            _ if self.ebb => {
                let s = reg_slot(r) as usize;
                if let Some(v) = self.cache[s] {
                    return v;
                }
                let off = if s == 31 { OFF_SP } else { s as i32 * 8 };
                let v = self.cld(I64, off);
                self.cache[s] = Some(v);
                v
            }
            _ => self.b.use_var(self.x[reg_slot(r) as usize]),
        }
    }
    fn w(&mut self, r: u8) -> Value {
        match r {
            ZR => self.iconst(I32, 0),
            _ => {
                let v = self.x(r);
                self.b.ins().ireduce(I32, v)
            }
        }
    }
    fn rv(&mut self, sf: bool, r: u8) -> Value {
        if sf {
            self.x(r)
        } else {
            self.w(r)
        }
    }
    fn setx(&mut self, r: u8, v: Value) {
        if r == ZR {
            return;
        }
        let s = reg_slot(r);
        self.wrote |= 1 << s;
        if self.ebb {
            self.cache[s as usize] = Some(v);
            self.dirty |= 1 << s;
            return;
        }
        self.b.def_var(self.x[s as usize], v);
    }
    fn setw(&mut self, r: u8, v: Value) {
        let v = self.b.ins().uextend(I64, v);
        self.setx(r, v)
    }
    fn setr(&mut self, sf: bool, r: u8, v: Value) {
        if sf {
            self.setx(r, v)
        } else {
            self.setw(r, v)
        }
    }
    fn flag(&mut self, k: usize) -> Value {
        self.touched_flags = true;
        self.b.use_var(self.f[k])
    }
    fn set_flags(&mut self, nzcv: [Value; 4]) {
        self.touched_flags = true;
        self.fdirty = true;
        for k in 0..4 {
            self.b.def_var(self.f[k], nzcv[k]);
        }
        self.repack_fw();
    }
    /// fw from the bits (pure: gone again if nothing saves it)
    fn repack_fw(&mut self) {
        let vals: Vec<Value> = (0..4).map(|k| self.b.use_var(self.f[k])).collect();
        let mut acc = vals[3];
        for k in 0..3 {
            let v = self.b.ins().ishl_imm(vals[k], (3 - k) as i64);
            acc = self.b.ins().bor(acc, v);
        }
        let acc = self.b.ins().uextend(I64, acc);
        self.b.def_var(self.fw, acc);
    }
    fn set_flags_imm(&mut self, nzcv: u8) {
        let v: Vec<Value> = (0..4).map(|k| self.iconst(I8, ((nzcv >> (3 - k)) & 1) as i64)).collect();
        self.set_flags([v[0], v[1], v[2], v[3]]);
        self.lazy = None;
    }

    /// load every register from c (entry, after calls)
    fn reload(&mut self) {
        self.lazy = None;
        if self.ebb {
            debug_assert!(self.dirty == 0 && self.vdirty == 0);
            self.cache = [None; 32];
            self.vcache = [None; 32];
            return;
        }
        for r in 0..32u8 {
            // a register written on some paths only is stored at every exit: it needs its value from c on the others
            if (self.vread | self.vwrite) & (1 << r) == 0 {
                continue;
            }
            let v = self.b.ins().load(I8X16, trusted(), self.c, OFF_V + 16 * r as i32);
            self.vclean.insert(v, r);
            self.b.def_var(self.vv[r as usize], v);
        }
        for s in 0..32u8 {
            let off = if s == 31 { OFF_SP } else { s as i32 * 8 };
            let v = self.b.ins().load(I64, trusted(), self.c, off);
            self.clean.insert(v, s);
            self.b.def_var(self.x[s as usize], v);
        }
        self.lazy = None;
    }
    fn fload(&mut self) {
        if !self.fl {
            return;
        }
        let f = self.cld(I64, OFF_NZCV);
        let mut v = [f; 4];
        for k in 0..4 {
            let s = self.b.ins().ushr_imm(f, (3 - k) as i64);
            let s = self.b.ins().band_imm(s, 1);
            v[k] = self.b.ins().ireduce(I8, s);
        }
        for k in 0..4 {
            self.b.def_var(self.f[k], v[k]);
        }
        self.b.def_var(self.fw, f);
        self.fclean = Some(v);
        self.fdirty = false;
        self.lazy = None;
    }
    fn fsave(&mut self) {
        if !self.fl {
            return;
        }
        // c->nzcv already holds them: nothing set them since it was loaded or stored on this path. (Comparing the
        // variables with fload's values misses this in blocks not yet sealed, where use_var gives a new parameter.)
        if !self.fdirty {
            return;
        }
        if let Some(v) = self.fclean {
            if (0..4).all(|k| self.b.use_var(self.f[k]) == v[k]) {
                return;
            }
        }
        let w = self.b.use_var(self.fw);
        self.cst(w, OFF_NZCV);
        self.fdirty = false;
    }
    /// store the written registers whose value c does not already hold
    fn sync(&mut self) {
        if self.ebb {
            for s in 0..32u8 {
                if self.dirty & (1 << s) != 0 {
                    let off = if s == 31 { OFF_SP } else { s as i32 * 8 };
                    self.b.ins().store(trusted(), self.cache[s as usize].unwrap(), self.c, off);
                }
                if self.vdirty & (1 << s) != 0 {
                    self.b.ins().store(trusted(), self.vcache[s as usize].unwrap(), self.c, OFF_V + 16 * s as i32);
                }
            }
            self.dirty = 0;
            self.vdirty = 0;
            return;
        }
        for r in 0..32u8 {
            if self.vwrite & (1 << r) == 0 {
                continue;
            }
            let v = self.b.use_var(self.vv[r as usize]);
            if self.vclean.get(&v) != Some(&r) {
                self.b.ins().store(trusted(), v, self.c, OFF_V + 16 * r as i32);
            }
        }
        for s in 0..32u8 {
            if self.wmask & (1 << s) == 0 {
                continue;
            }
            let v = self.b.use_var(self.x[s as usize]);
            if self.clean.get(&v) == Some(&s) {
                continue;
            }
            let off = if s == 31 { OFF_SP } else { s as i32 * 8 };
            self.b.ins().store(trusted(), v, self.c, off);
        }
    }

    // ---- control flow helpers

    fn label(&mut self, a: u64) -> Block {
        *self.labels.entry(a).or_insert_with(|| self.b.create_block())
    }
    /// before a jump to a block other predecessors also reach: registers back to c (EBB mode)
    fn edge(&mut self) {
        if self.ebb {
            self.sync();
        }
    }
    /// a block entered from more than one place, or from nowhere: nothing cached
    fn fresh(&mut self) {
        self.fdirty = true;
        if self.ebb {
            self.dirty = 0;
            self.cache = [None; 32];
            self.vdirty = 0;
            self.vcache = [None; 32];
        }
    }
    fn switch_to(&mut self, blk: Block) {
        if !self.terminated {
            self.edge();
            self.b.ins().jump(blk, &[]);
        }
        self.b.switch_to_block(blk);
        self.fresh();
        self.terminated = false;
        self.lazy = None;
    }
    /// after an unconditional exit: a block nothing reaches, for whatever is emitted before the next label
    fn dead(&mut self) {
        let blk = self.b.create_block();
        self.b.switch_to_block(blk);
        self.fresh();
        self.terminated = false;
        self.lazy = None;
    }
    fn ret(&mut self) {
        let blk = match self.ret_block {
            Some(b) => b,
            None => {
                let b = self.b.create_block();
                self.ret_block = Some(b);
                b
            }
        };
        self.b.ins().jump(blk, &[]);
        self.terminated = true;
    }
    fn exit_ret(&mut self) {
        self.sync();
        self.fsave();
        self.ret();
    }
    /// a jump (not a call) to t
    fn jump_to(&mut self, t: u64, pc: u64) {
        if self.lf.p.unit_of.get(&t) == Some(&self.u.id) {
            self.edge();
            let blk = self.label(t);
            self.b.ins().jump(blk, &[]);
            self.terminated = true;
            return;
        }
        if let Some(&(uu, e)) = self.lf.p.entry_of.get(&t) {
            self.sync();
            self.fsave();
            let f = self.unit_ref(uu);
            let ev = self.iconst(I32, e as i64);
            self.b.ins().return_call(f, &[self.c, ev]);
            self.terminated = true;
            return;
        }
        self.sync();
        let (a, b) = (self.iconst(I64, pc as i64), self.iconst(I64, t as i64));
        self.rt("aot_bad_branch", &[self.c, a, b]);
        self.ret();
    }
    /// conditional jump to t, else go on
    fn branch_if(&mut self, cond: Value, t: u64, pc: u64) {
        self.edge();
        let next = self.b.create_block();
        if self.lf.p.unit_of.get(&t) == Some(&self.u.id) {
            let blk = self.label(t);
            self.b.ins().brif(cond, blk, &[], next, &[]);
        } else {
            let away = self.b.create_block();
            self.b.ins().brif(cond, away, &[], next, &[]);
            let keep = (self.cache, self.vcache, self.fdirty);
            self.b.switch_to_block(away);
            self.jump_to(t, pc);
            (self.cache, self.vcache, self.fdirty) = keep;
        }
        // the fall-through block has this one as its only predecessor: what is cached stays valid
        self.b.switch_to_block(next);
        self.terminated = false;
        self.lazy = None;
    }
    fn eh_check(&mut self, pc: u64) {
        if self.lf.p.go {
            return self.go_check(pc);
        }
        let s = self.lf.p.eh.site(pc);
        let key = s.key.wrapping_sub(self.lf.m.base);
        let exc = self.cld(I64, -8);
        let next = self.b.create_block();
        let keep = (self.cache, self.vcache, self.fdirty);
        match s.pad {
            Some(lp) if self.lf.p.unit_of.get(&lp) == Some(&self.u.id) => {
                let cold = self.b.create_block();
                self.b.ins().brif(exc, cold, &[], next, &[]);
                self.b.set_cold_block(cold);
                self.b.switch_to_block(cold);
                let k = self.iconst(I64, key as i64);
                let r = self.rt("aot_eh_unwind", &[self.c, k]).unwrap();
                let land = self.b.create_block();
                let back = self.b.create_block();
                self.b.ins().brif(r, land, &[], back, &[]);
                self.b.switch_to_block(back);
                self.ret();
                self.b.switch_to_block(land);
                self.reload();
                let blk = self.label(lp);
                self.b.ins().jump(blk, &[]);
            }
            _ => {
                // every call site with this key shares one block (the C backend's compiler merges them too)
                // every call site with this key shares one block, which passes the key to the unit's one unwind
                // exit (each exit repeats the epilogue)
                match self.unwind_blocks.get(&key) {
                    Some(&blk) => {
                        self.b.ins().brif(exc, blk, &[], next, &[]);
                    }
                    None => {
                        let blk = self.b.create_block();
                        self.unwind_blocks.insert(key, blk);
                        self.b.ins().brif(exc, blk, &[], next, &[]);
                        self.b.set_cold_block(blk);
                        self.b.switch_to_block(blk);
                        let exit = match self.unwind_exit {
                            Some(b) => b,
                            None => {
                                let b = self.b.create_block();
                                self.b.append_block_param(b, I64);
                                self.b.set_cold_block(b);
                                self.unwind_exit = Some(b);
                                b
                            }
                        };
                        let k = self.iconst(I64, (key | 1) as i64);
                        self.b.ins().jump(exit, &[k.into()]);
                    }
                }
            }
        }
        self.b.switch_to_block(next);
        (self.cache, self.vcache, self.fdirty) = keep;
        self.terminated = false;
        self.lazy = None;
    }
    /// Go programs (Lifter::go_check): after every call, an exception, a pending jump or a return to another pc than
    /// this return site goes to aot_go_after: 1 lands on the pad, 2 goes on here, 0 returns.
    fn go_check(&mut self, pc: u64) {
        let s = self.lf.p.eh.site(pc);
        let key = pc.wrapping_sub(self.lf.m.base);
        let pad = s.pad.filter(|lp| self.lf.p.unit_of.get(lp) == Some(&self.u.id));
        let exc = self.cld(I64, -8);
        let lr = self.b.ins().load(I64, trusted(), self.c, 30 * 8);
        let ret = self.img(pc + 4);
        let off = self.b.ins().icmp(IntCC::NotEqual, lr, ret);
        let has = self.b.ins().icmp_imm(IntCC::NotEqual, exc, 0);
        let any = self.b.ins().bor(off, has);
        let next = self.b.create_block();
        let keep = (self.cache, self.vcache, self.fdirty);
        let cold = self.b.create_block();
        self.b.ins().brif(any, cold, &[], next, &[]);
        self.b.set_cold_block(cold);
        self.b.switch_to_block(cold);
        let k = self.iconst(I64, (key | pad.is_none() as u64) as i64);
        let c = self.c;
        let r = self.rt("aot_go_after", &[c, k, ret]).unwrap();
        let back = self.b.create_block();
        let go_on = self.b.create_block();
        if let Some(lp) = pad {
            let land = self.b.create_block();
            let not_land = self.b.create_block();
            let one = self.b.ins().icmp_imm(IntCC::Equal, r, 1);
            self.b.ins().brif(one, land, &[], not_land, &[]);
            self.b.switch_to_block(land);
            self.reload();
            let blk = self.label(lp);
            self.b.ins().jump(blk, &[]);
            self.b.switch_to_block(not_land);
        }
        self.b.ins().brif(r, go_on, &[], back, &[]);
        self.b.switch_to_block(back);
        self.ret();
        self.b.switch_to_block(go_on);
        // the jump's target is this return site: the registers are the ones the code that jumped set
        self.reload();
        self.fload();
        self.b.ins().jump(next, &[]);
        self.b.switch_to_block(next);
        (self.cache, self.vcache, self.fdirty) = keep;
        self.terminated = false;
        self.lazy = None;
    }

    /// call unit / bridge / runtime with everything synced, reload afterwards
    fn call_unit(&mut self, t: u64, pc: u64) {
        if let Some(&(uu, e)) = self.lf.p.entry_of.get(&t) {
            self.sync();
            self.fsave();
            let f = self.unit_ref(uu);
            let ev = self.iconst(I32, e as i64);
            self.b.ins().call(f, &[self.c, ev]);
            self.reload();
            self.fload();
        } else {
            self.sync();
            let (a, b) = (self.iconst(I64, pc as i64), self.iconst(I64, t as i64));
            self.rt("aot_bad_branch", &[self.c, a, b]);
            self.reload();
        }
    }
    fn import_call(&mut self, i: usize) {
        if self.lf.m.imports[i].name == "__Unwind_Resume" {
            let x0 = self.x(0);
            self.cst(x0, -8);
            return;
        }
        self.lf.used_imports.insert(i);
        let f = self.fref(1, i as u32, sysv_sig(&[I64], None));
        self.b.ins().call(f, &[self.c]);
    }

    // ---- conditions and flags

    fn not(&mut self, v: Value) -> Value {
        self.b.ins().bxor_imm(v, 1)
    }
    fn cond(&mut self, cc: u8) -> Value {
        if cc >= 14 {
            return self.iconst(I8, 1);
        }
        if let Some(l) = self.lazy {
            if let Some(v) = self.lazy_cond(l, cc) {
                return v;
            }
        }
        let base = cc & !1;
        let v = match base {
            0 => self.flag(1),
            2 => self.flag(2),
            4 => self.flag(0),
            6 => self.flag(3),
            8 => {
                let c = self.flag(2);
                let z = self.flag(1);
                let nz = self.not(z);
                self.b.ins().band(c, nz)
            }
            10 => {
                let n = self.flag(0);
                let v = self.flag(3);
                self.b.ins().icmp(IntCC::Equal, n, v)
            }
            _ => {
                let n = self.flag(0);
                let v = self.flag(3);
                let ge = self.b.ins().icmp(IntCC::Equal, n, v);
                let z = self.flag(1);
                let nz = self.not(z);
                self.b.ins().band(ge, nz)
            }
        };
        if cc & 1 == 1 {
            self.not(v)
        } else {
            v
        }
    }
    fn lazy_cond(&mut self, l: Lazy, cc: u8) -> Option<Value> {
        self.touched_flags = true;
        let ic = |cc: u8| -> Option<IntCC> {
            Some(match cc {
                0 => IntCC::Equal,
                1 => IntCC::NotEqual,
                2 => IntCC::UnsignedGreaterThanOrEqual,
                3 => IntCC::UnsignedLessThan,
                8 => IntCC::UnsignedGreaterThan,
                9 => IntCC::UnsignedLessThanOrEqual,
                10 => IntCC::SignedGreaterThanOrEqual,
                11 => IntCC::SignedLessThan,
                12 => IntCC::SignedGreaterThan,
                13 => IntCC::SignedLessThanOrEqual,
                _ => return None,
            })
        };
        match l {
            Lazy::Sub(a, b, r) => match cc {
                4 | 5 => {
                    let z = self.iconst(self.b.func.dfg.value_type(r), 0);
                    Some(self.b.ins().icmp(if cc == 4 { IntCC::SignedLessThan } else { IntCC::SignedGreaterThanOrEqual }, r, z))
                }
                _ => ic(cc).map(|c| self.b.ins().icmp(c, a, b)),
            },
            Lazy::Add(_, _, r) => match cc {
                0 | 1 | 4 | 5 => {
                    let z = self.iconst(self.b.func.dfg.value_type(r), 0);
                    let c = [IntCC::Equal, IntCC::NotEqual, IntCC::SignedLessThan, IntCC::SignedGreaterThanOrEqual][match cc {
                        0 => 0,
                        1 => 1,
                        4 => 2,
                        _ => 3,
                    }];
                    Some(self.b.ins().icmp(c, r, z))
                }
                _ => None,
            },
            Lazy::Logic(r) => {
                let z = self.iconst(self.b.func.dfg.value_type(r), 0);
                let c = match cc {
                    0 => IntCC::Equal,
                    1 => IntCC::NotEqual,
                    4 | 11 => IntCC::SignedLessThan,
                    5 | 10 => IntCC::SignedGreaterThanOrEqual,
                    12 => IntCC::SignedGreaterThan,
                    13 => IntCC::SignedLessThanOrEqual,
                    2 | 6 | 8 => return Some(self.iconst(I8, 0)),
                    _ => return Some(self.iconst(I8, 1)),
                };
                Some(self.b.ins().icmp(c, r, z))
            }
        }
    }
    fn nz_of(&mut self, r: Value) -> (Value, Value) {
        let t = self.b.func.dfg.value_type(r);
        let z0 = self.iconst(t, 0);
        let n = self.b.ins().icmp(IntCC::SignedLessThan, r, z0);
        let z = self.b.ins().icmp(IntCC::Equal, r, z0);
        (n, z)
    }
    fn subs(&mut self, a: Value, b: Value) -> Value {
        let r = self.b.ins().isub(a, b);
        let (n, z) = self.nz_of(r);
        let c = self.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, a, b);
        let x1 = self.b.ins().bxor(a, b);
        let x2 = self.b.ins().bxor(a, r);
        let vv = self.b.ins().band(x1, x2);
        let t = self.b.func.dfg.value_type(r);
        let z0 = self.iconst(t, 0);
        let v = self.b.ins().icmp(IntCC::SignedLessThan, vv, z0);
        self.set_flags([n, z, c, v]);
        self.lazy = Some(Lazy::Sub(a, b, r));
        r
    }
    fn adds(&mut self, a: Value, b: Value) -> Value {
        let r = self.b.ins().iadd(a, b);
        let (n, z) = self.nz_of(r);
        let c = self.b.ins().icmp(IntCC::UnsignedLessThan, r, a);
        let x1 = self.b.ins().bxor(a, r);
        let x2 = self.b.ins().bxor(b, r);
        let vv = self.b.ins().band(x1, x2);
        let t = self.b.func.dfg.value_type(r);
        let z0 = self.iconst(t, 0);
        let v = self.b.ins().icmp(IntCC::SignedLessThan, vv, z0);
        self.set_flags([n, z, c, v]);
        self.lazy = Some(Lazy::Add(a, b, r));
        r
    }
    fn adcs(&mut self, a: Value, b: Value) -> Value {
        let t = self.b.func.dfg.value_type(a);
        let cin = self.flag(2);
        let cin = self.b.ins().uextend(t, cin);
        let s = self.b.ins().iadd(a, b);
        let c1 = self.b.ins().icmp(IntCC::UnsignedLessThan, s, a);
        let r = self.b.ins().iadd(s, cin);
        let c2 = self.b.ins().icmp(IntCC::UnsignedLessThan, r, s);
        let c = self.b.ins().bor(c1, c2);
        let (n, z) = self.nz_of(r);
        let x1 = self.b.ins().bxor(a, r);
        let x2 = self.b.ins().bxor(b, r);
        let vv = self.b.ins().band(x1, x2);
        let z0 = self.iconst(t, 0);
        let v = self.b.ins().icmp(IntCC::SignedLessThan, vv, z0);
        self.set_flags([n, z, c, v]);
        self.lazy = None;
        r
    }
    fn logs(&mut self, r: Value) -> Value {
        let (n, z) = self.nz_of(r);
        let zero = self.iconst(I8, 0);
        self.set_flags([n, z, zero, zero]);
        self.lazy = Some(Lazy::Logic(r));
        r
    }

    // ---- operands

    fn shifted(&mut self, sf: bool, v: Value, sh: Sh, amt: u8) -> Value {
        if amt == 0 {
            return v;
        }
        let a = amt as i64;
        match sh {
            Sh::Lsl => self.b.ins().ishl_imm(v, a),
            Sh::Lsr => self.b.ins().ushr_imm(v, a),
            Sh::Asr => self.b.ins().sshr_imm(v, a),
            Sh::Ror => {
                let _ = sf;
                self.b.ins().rotr_imm(v, a)
            }
        }
    }
    fn extended(&mut self, r: u8, e: Ext, amt: u8) -> Value {
        let x = self.x(r);
        let v = match e {
            Ext::Uxtb | Ext::Uxth | Ext::Uxtw | Ext::Sxtb | Ext::Sxth | Ext::Sxtw => {
                let t = match e {
                    Ext::Uxtb | Ext::Sxtb => I8,
                    Ext::Uxth | Ext::Sxth => I16,
                    _ => I32,
                };
                let n = self.b.ins().ireduce(t, x);
                if matches!(e, Ext::Uxtb | Ext::Uxth | Ext::Uxtw) {
                    self.b.ins().uextend(I64, n)
                } else {
                    self.b.ins().sextend(I64, n)
                }
            }
            Ext::Uxtx | Ext::Sxtx => x,
        };
        if amt == 0 {
            v
        } else {
            self.b.ins().ishl_imm(v, amt as i64)
        }
    }
    fn narrow(&mut self, sf: bool, v: Value) -> Value {
        if sf {
            v
        } else {
            self.b.ins().ireduce(I32, v)
        }
    }
    /// (address, writeback)
    fn mem_addr(&mut self, rn: u8, addr: Addr, pc: u64) -> (Value, Option<(u8, Value)>) {
        match addr {
            Addr::Imm { off, mode: Mode::Offset } => {
                let b = self.x(rn);
                (self.b.ins().iadd_imm(b, off), None)
            }
            Addr::Imm { off, mode: Mode::Pre } => {
                let b = self.x(rn);
                let a = self.b.ins().iadd_imm(b, off);
                (a, Some((rn, a)))
            }
            Addr::Imm { off, mode: Mode::Post } => {
                let a = self.x(rn);
                let n = self.b.ins().iadd_imm(a, off);
                (a, Some((rn, n)))
            }
            Addr::Reg { rm, ext, amt } => {
                let b = self.x(rn);
                let o = self.extended(rm, ext, amt);
                (self.b.ins().iadd(b, o), None)
            }
            Addr::Lit { off } => (self.img((pc as i64 + off) as u64), None),
        }
    }
    fn wb(&mut self, w: Option<(u8, Value)>) {
        if let Some((r, v)) = w {
            self.setx(r, v);
        }
    }
    fn gload(&mut self, size: u8, sext: u8, a: Value) -> Value {
        let f = guest();
        match (size, sext) {
            (3, _) => self.b.ins().load(I64, f, a, 0),
            (0, 0) => self.b.ins().uload8(I64, f, a, 0),
            (1, 0) => self.b.ins().uload16(I64, f, a, 0),
            (2, 0) => self.b.ins().uload32(f, a, 0),
            (0, 2) => self.b.ins().sload8(I64, f, a, 0),
            (1, 2) => self.b.ins().sload16(I64, f, a, 0),
            (2, _) => self.b.ins().sload32(f, a, 0),
            (0, _) => {
                let v = self.b.ins().sload8(I32, f, a, 0);
                self.b.ins().uextend(I64, v)
            }
            _ => {
                let v = self.b.ins().sload16(I32, f, a, 0);
                self.b.ins().uextend(I64, v)
            }
        }
    }
    fn gstore(&mut self, size: u8, v: Value, a: Value, off: i32) {
        let f = guest();
        match size {
            0 => {
                self.b.ins().istore8(f, v, a, off);
            }
            1 => {
                self.b.ins().istore16(f, v, a, off);
            }
            2 => {
                self.b.ins().istore32(f, v, a, off);
            }
            _ => {
                self.b.ins().store(f, v, a, off);
            }
        }
    }
    fn cast(&mut self, t: Type, v: Value) -> Value {
        if self.b.func.dfg.value_type(v) == t {
            return v;
        }
        self.b.ins().bitcast(t, MemFlagsData::new().with_endianness(ir::Endianness::Little), v)
    }
    fn vfull(&mut self, r: u8) -> Value {
        if !self.ebb {
            self.vread_seen |= 1 << r;
            return self.b.use_var(self.vv[r as usize]);
        }
        if let Some(v) = self.vcache[r as usize] {
            return v;
        }
        let v = self.b.ins().load(I8X16, trusted(), self.c, OFF_V + 16 * r as i32);
        self.vcache[r as usize] = Some(v);
        v
    }
    fn vput(&mut self, r: u8, v: Value) {
        let v = self.cast(I8X16, v);
        if !self.ebb {
            self.vwrite_seen |= 1 << r;
            self.b.def_var(self.vv[r as usize], v);
            return;
        }
        self.vcache[r as usize] = Some(v);
        self.vdirty |= 1 << r;
    }
    /// a load from cpu_t at `off`: a vector register's bytes come from its cached value
    fn cld(&mut self, t: Type, off: i32) -> Value {
        if !(OFF_V..OFF_V + 512).contains(&off) {
            return self.b.ins().load(t, trusted(), self.c, off);
        }
        let (r, sub) = (((off - OFF_V) / 16) as u8, (off - OFF_V) % 16);
        let f = self.vfull(r);
        if t == I128 {
            let d = self.cast(I64X2, f);
            let lo = self.b.ins().extractlane(d, 0);
            let hi = self.b.ins().extractlane(d, 1);
            return self.b.ins().iconcat(lo, hi);
        }
        if t.bits() == 128 {
            return self.cast(t, f);
        }
        let lv = t.by(128 / t.bits()).unwrap();
        let bytes = t.bytes() as i32;
        assert!(sub % bytes == 0);
        let v = self.cast(lv, f);
        self.b.ins().extractlane(v, (sub / bytes) as u8)
    }
    /// a store into cpu_t at `off` (vector registers: into the cached value)
    fn cst(&mut self, v: Value, off: i32) {
        if !(OFF_V..OFF_V + 512).contains(&off) {
            self.b.ins().store(trusted(), v, self.c, off);
            return;
        }
        let (r, sub) = (((off - OFF_V) / 16) as u8, (off - OFF_V) % 16);
        let t = self.b.func.dfg.value_type(v);
        if t == I128 {
            let (lo, hi) = self.b.ins().isplit(v);
            let z = self.b.ins().iconst(I64, 0);
            let d = self.b.ins().splat(I64X2, z);
            let d = self.b.ins().insertlane(d, lo, 0);
            let d = self.b.ins().insertlane(d, hi, 1);
            self.vput(r, d);
            return;
        }
        if t.bits() == 128 {
            self.vput(r, v);
            return;
        }
        let lv = t.by(128 / t.bits()).unwrap();
        let bytes = t.bytes() as i32;
        assert!(sub % bytes == 0);
        let f = self.vfull(r);
        let f = self.cast(lv, f);
        let f = self.b.ins().insertlane(f, v, (sub / bytes) as u8);
        self.vput(r, f);
    }
    fn vaddr(&self, r: u8) -> i32 {
        OFF_V + 16 * r as i32
    }
    /// c->v[r] = zero-extended value (i8..i64 or i128 or f32/f64)
    fn vset(&mut self, r: u8, v: Value) {
        let t = self.b.func.dfg.value_type(v);
        if t == I128 {
            let o = self.vaddr(r);
            self.cst(v, o);
            return;
        }
        let full = match t {
            F32 => self.b.ins().scalar_to_vector(F32X4, v),
            F64 => self.b.ins().scalar_to_vector(F64X2, v),
            I64 => self.b.ins().scalar_to_vector(I64X2, v),
            _ => {
                let w = self.b.ins().uextend(I64, v);
                self.b.ins().scalar_to_vector(I64X2, w)
            }
        };
        self.vput(r, full);
    }
    fn vget(&mut self, r: u8, t: Type) -> Value {
        let o = self.vaddr(r);
        self.cld(t, o)
    }
    fn ftype(&self, ftype: u8) -> R<Type> {
        // as the C backend's fpacc(): single for 0, the double lane otherwise (half forms that matter are special-cased)
        match ftype {
            0 => Ok(F32),
            _ => Ok(F64),
        }
    }
    /// `fcmpe` (C's < and its kin) raises invalid for a quiet NaN too, which cranelift's compare (ucomisd) does not:
    /// a compare by the runtime before it, when `when`, in programs that can see the flags.
    fn cmpe(&mut self, e: bool, when: Option<Value>, a: Value, b: Value) {
        if !e || !self.lf.p.fpflags {
            return;
        }
        let wide = |x: &mut Self, v: Value| {
            let v = if x.b.func.dfg.value_type(v) == F32 { x.b.ins().fpromote(F64, v) } else { v };
            match when {
                Some(c) => {
                    let z = x.b.ins().f64const(0.0);
                    x.b.ins().select(c, v, z)
                }
                None => v,
            }
        };
        let (a, b) = (wide(self, a), wide(self, b));
        self.rt("aot_x_cmpe", &[a, b]);
    }
    fn fcmp_flags(&mut self, a: Value, b: Value) {
        let n = self.b.ins().fcmp(FloatCC::LessThan, a, b);
        let z = self.b.ins().fcmp(FloatCC::Equal, a, b);
        let c = self.not(n);
        let v = self.b.ins().fcmp(FloatCC::Unordered, a, b);
        self.set_flags([n, z, c, v]);
        self.lazy = None;
    }

    // ---- vector registers (they stay in c; lane operations are loads and stores of lanes)

    fn lane_off(&self, r: u8, size: u8, i: u32) -> i32 {
        self.vaddr(r) + ((i << size) as i32)
    }
    fn lane(&mut self, r: u8, size: u8, i: u32) -> Value {
        let t = [I8, I16, I32, I64][size as usize];
        let o = self.lane_off(r, size, i);
        self.cld(t, o)
    }
    fn flane(&mut self, r: u8, sz: u8, i: u32) -> Value {
        let t = if sz == 0 { F32 } else { F64 };
        let o = self.vaddr(r) + (i as i32) * (if sz == 0 { 4 } else { 8 });
        self.cld(t, o)
    }
    /// write lanes computed beforehand to c->v[rd], the rest of the register zero. The lanes go into a zero vector of
    /// their type (they were stored to a stack slot one at a time and read back, which made nbody's FP slow).
    fn put_lanes(&mut self, rd: u8, vals: &[Value]) {
        let Some(&v0) = vals.first() else {
            let z = self.iconst(I64, 0);
            let z = self.b.ins().splat(I64X2, z);
            self.vput(rd, z);
            return;
        };
        let t = self.b.func.dfg.value_type(v0);
        if vals.iter().any(|&v| self.b.func.dfg.value_type(v) != t) || vals.len() as u32 * t.bytes() > 16 {
            // lanes of different widths: one after another through a stack slot
            let ss = self.b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 16, 4));
            let z = self.iconst(I64, 0);
            self.b.ins().stack_store(I64, z, ss, 0);
            self.b.ins().stack_store(I64, z, ss, 8);
            let mut off = 0;
            for &v in vals {
                let w = self.b.func.dfg.value_type(v).bytes() as i32;
                self.b.ins().stack_store(I64, v, ss, off);
                off += w;
            }
            let lo = self.b.ins().stack_load(I64, I64, ss, 0);
            let hi = self.b.ins().stack_load(I64, I64, ss, 8);
            let o = self.vaddr(rd);
            self.cst(lo, o);
            self.cst(hi, o + 8);
            return;
        }
        let vt = t.by(16 / t.bytes()).unwrap();
        let z = self.iconst(I64, 0);
        let z = self.b.ins().splat(I64X2, z);
        let mut v = self.cast(vt, z);
        for (k, &x) in vals.iter().enumerate() {
            v = self.b.ins().insertlane(v, x, k as u8);
        }
        self.vput(rd, v);
    }
    /// The whole-vector form of a vector FP operation, where Cranelift has one with the same result as the arm64
    /// instruction in every lane. `None`: the lane-by-lane form.
    fn vfp_whole(&mut self, op: FOp, sz: u8, n: u8, rd: u8, rn: u8, rm: u8, idx: u8) -> Option<()> {
        let bytes = n as u32 * if sz == 0 { 4 } else { 8 };
        if n < 2 || !(bytes == 8 || bytes == 16) {
            return None;
        }
        // the upper half would raise flags for lanes that the instruction doesn't use
        if self.lf.p.fpflags && bytes == 8 {
            return None;
        }
        let vt = if sz == 0 { F32X4 } else { F64X2 };
        // (FMAX/FMIN stay lane by lane: the vector forms give another NaN than arm64 for fmax v, v, v with a NaN lane)
        let binary = matches!(op, FOp::Add | FOp::Sub | FOp::Mul | FOp::Div | FOp::Eq | FOp::Gt | FOp::Ge);
        let unary = matches!(op, FOp::Abs | FOp::Neg | FOp::Sqrt | FOp::FrintP | FOp::FrintM | FOp::FrintZ | FOp::FrintN);
        if !binary && !unary {
            return None;
        }
        let a = self.vfull(rn);
        let a = self.cast(vt, a);
        let b = if !binary {
            a
        } else if idx == 255 {
            let b = self.vfull(rm);
            self.cast(vt, b)
        } else {
            let b = self.vfull(rm);
            let b = self.cast(vt, b);
            let e = self.b.ins().extractlane(b, idx);
            self.b.ins().splat(vt, e)
        };
        let i = self.b.ins();
        let r = match op {
            FOp::Add => i.fadd(a, b),
            FOp::Sub => i.fsub(a, b),
            FOp::Mul => i.fmul(a, b),
            FOp::Div => i.fdiv(a, b),
            FOp::Eq => i.fcmp(FloatCC::Equal, a, b),
            FOp::Gt => i.fcmp(FloatCC::GreaterThan, a, b),
            FOp::Ge => i.fcmp(FloatCC::GreaterThanOrEqual, a, b),
            FOp::Abs => i.fabs(a),
            FOp::Neg => i.fneg(a),
            FOp::Sqrt => i.sqrt(a),
            FOp::FrintP => i.ceil(a),
            FOp::FrintM => i.floor(a),
            FOp::FrintZ => i.trunc(a),
            _ => i.nearest(a),
        };
        let mut r = self.cast(I64X2, r);
        if bytes == 8 {
            let z = self.iconst(I64, 0);
            r = self.b.ins().insertlane(r, z, 1);
        }
        self.vput(rd, r);
        Some(())
    }
    fn hi0(&mut self, q: bool, rd: u8) {
        if !q {
            let z = self.iconst(I64, 0);
            let o = self.vaddr(rd);
            self.cst(z, o + 8);
        }
    }
    fn vty(size: u8) -> Type {
        [I8X16, I16X8, I32X4, I64X2][size as usize]
    }
    fn mask_of(&mut self, c: Value, t: Type) -> Value {
        // a 0/1 compare result to all ones or zero in a lane of type t
        let v = self.b.ins().uextend(t, c);
        self.b.ins().ineg(v)
    }
    fn mask_of8(&mut self, c: Value, t: Type) -> Value {
        if t == I8 {
            self.b.ins().ineg(c)
        } else {
            self.mask_of(c, t)
        }
    }
    fn fzero(&mut self, t: Type) -> Value {
        if t == F32 {
            self.b.ins().f32const(0.0)
        } else {
            self.b.ins().f64const(0.0)
        }
    }
    /// arm64 FMAXNM / FMINNM: a NaN operand gives the other one
    fn fmaxnm(&mut self, a: Value, b: Value, max: bool) -> Value {
        let m = if max { self.b.ins().fmax(a, b) } else { self.b.ins().fmin(a, b) };
        let bn = self.b.ins().fcmp(FloatCC::Unordered, b, b);
        let r = self.b.ins().select(bn, a, m);
        let an = self.b.ins().fcmp(FloatCC::Unordered, a, a);
        self.b.ins().select(an, b, r)
    }
    /// round to nearest, ties away from zero (FRINTA, FCVTA*)
    fn round_away(&mut self, a: Value) -> Value {
        let t = self.b.func.dfg.value_type(a);
        let tr = self.b.ins().trunc(a);
        let d = self.b.ins().fsub(a, tr);
        let d = self.b.ins().fabs(d);
        let half = if t == F32 { self.b.ins().f32const(0.5) } else { self.b.ins().f64const(0.5) };
        let one = if t == F32 { self.b.ins().f32const(1.0) } else { self.b.ins().f64const(1.0) };
        let one = self.b.ins().fcopysign(one, a);
        let up = self.b.ins().fadd(tr, one);
        let ge = self.b.ins().fcmp(FloatCC::GreaterThanOrEqual, d, half);
        self.b.ins().select(ge, up, tr)
    }
    /// FRINTX / FRINTI: to an integer in the current rounding mode (fesetround, FPCR on MXCSR), which Cranelift's
    /// `nearest` (always to even) ignores. Adding and taking away 2^52 (2^23) rounds in whatever mode MXCSR has;
    /// values that large are integers already, and NaN goes through the add, which quiets it as FRINTX does.
    fn rint_cur(&mut self, a: Value) -> Value {
        let t = self.b.func.dfg.value_type(a);
        let big = if t == F32 { self.b.ins().f32const(8388608.0) } else { self.b.ins().f64const(4503599627370496.0) };
        let s = self.b.ins().fcopysign(big, a);
        let r = self.b.ins().fadd(a, s);
        let r = self.b.ins().fsub(r, s);
        let r = self.b.ins().fcopysign(r, a);
        let ax = self.b.ins().fabs(a);
        let small = self.b.ins().fcmp(FloatCC::UnorderedOrLessThan, ax, big);
        self.b.ins().select(small, r, a)
    }
    fn vfp(&mut self, op: FOp, sz: u8, n: u8, rd: u8, rn: u8, rm: u8, idx: u8) -> R<()> {
        if self.vfp_whole(op, sz, n, rd, rn, rm, idx).is_some() {
            return Ok(());
        }
        let ft = if sz == 0 { F32 } else { F64 };
        let it = if sz == 0 { I32 } else { I64 };
        let mut out = vec![];
        for i in 0..n as u32 {
            let a = self.flane(rn, sz, i);
            let b = if idx == 255 { self.flane(rm, sz, i) } else { self.flane(rm, sz, idx as u32) };
            let int_lane = |fx: &mut Self, c: Value| fx.mask_of(c, it);
            let v = match op {
                FOp::Add => self.b.ins().fadd(a, b),
                FOp::Sub => self.b.ins().fsub(a, b),
                FOp::Mul => self.b.ins().fmul(a, b),
                FOp::Div => self.b.ins().fdiv(a, b),
                FOp::Mla | FOp::Mls => {
                    let acc = self.flane(rd, sz, i);
                    let a = if op == FOp::Mls { self.b.ins().fneg(a) } else { a };
                    self.fma(a, b, acc)
                }
                FOp::Max => self.b.ins().fmax(a, b),
                FOp::Min => self.b.ins().fmin(a, b),
                FOp::Maxnm => self.fmaxnm(a, b, true),
                FOp::Minnm => self.fmaxnm(a, b, false),
                FOp::Abd => {
                    let d = self.b.ins().fsub(a, b);
                    self.b.ins().fabs(d)
                }
                FOp::Abs => self.b.ins().fabs(a),
                FOp::Neg => self.b.ins().fneg(a),
                FOp::FrintN => self.b.ins().nearest(a),
                FOp::FrintX => self.rint_cur(a),
                FOp::FrintP => self.b.ins().ceil(a),
                FOp::FrintM => self.b.ins().floor(a),
                FOp::FrintZ => self.b.ins().trunc(a),
                FOp::FrintA => self.round_away(a),
                FOp::Sqrt => self.b.ins().sqrt(a),
                FOp::Eq | FOp::Gt | FOp::Ge => {
                    let cc = match op {
                        FOp::Eq => FloatCC::Equal,
                        FOp::Gt => FloatCC::GreaterThan,
                        _ => FloatCC::GreaterThanOrEqual,
                    };
                    let c = self.b.ins().fcmp(cc, a, b);
                    int_lane(self, c)
                }
                FOp::Eqz | FOp::Gtz | FOp::Gez | FOp::Ltz | FOp::Lez => {
                    let z = self.fzero(ft);
                    let cc = match op {
                        FOp::Eqz => FloatCC::Equal,
                        FOp::Gtz => FloatCC::GreaterThan,
                        FOp::Gez => FloatCC::GreaterThanOrEqual,
                        FOp::Ltz => FloatCC::LessThan,
                        _ => FloatCC::LessThanOrEqual,
                    };
                    let c = self.b.ins().fcmp(cc, a, z);
                    int_lane(self, c)
                }
                FOp::Cvtzs | FOp::Cvtzu => {
                    let d = if ft == F32 { self.b.ins().fpromote(F64, a) } else { a };
                    if op == FOp::Cvtzs {
                        self.b.ins().fcvt_to_sint_sat(it, d)
                    } else {
                        self.b.ins().fcvt_to_uint_sat(it, d)
                    }
                }
                FOp::Scvtf | FOp::Ucvtf => {
                    let x = self.lane(rn, if sz == 0 { 2 } else { 3 }, i);
                    if op == FOp::Scvtf {
                        self.b.ins().fcvt_from_sint(ft, x)
                    } else {
                        self.b.ins().fcvt_from_uint(ft, x)
                    }
                }
                FOp::Recpe | FOp::Rsqrte => {
                    let x = self.lane(rn, if sz == 0 { 2 } else { 3 }, i);
                    let x = self.ext(x, I64, false);
                    let nb = self.iconst(I32, if sz == 0 { 32 } else { 64 });
                    let r = self.rt(if op == FOp::Recpe { "aot_x_frecpe" } else { "aot_x_frsqrte" }, &[x, nb]).unwrap();
                    self.narrow_to(r, it)
                }
                FOp::Recps | FOp::Rsqrts => {
                    // 2 - a*b (FRECPS) or (3 - a*b) / 2 (FRSQRTS) in one rounding; inf * 0 gives 2 or 1.5
                    let k = |fx: &mut Self, v: f64| if ft == F32 { fx.b.ins().f32const(v as f32) } else { fx.b.ins().f64const(v) };
                    let (mut a2, mut b2) = (a, b);
                    let c0 = if op == FOp::Recps { k(self, 2.0) } else { k(self, 1.5) };
                    if op == FOp::Rsqrts {
                        let aa = self.b.ins().fabs(a);
                        let ab = self.b.ins().fabs(b);
                        let ge = self.b.ins().fcmp(FloatCC::GreaterThanOrEqual, aa, ab);
                        let h = k(self, 0.5);
                        let ah = self.b.ins().fmul(a, h);
                        let bh = self.b.ins().fmul(b, h);
                        a2 = self.b.ins().select(ge, ah, a);
                        b2 = self.b.ins().select(ge, b, bh);
                    }
                    let na = self.b.ins().fneg(a2);
                    let r = self.fma(na, b2, c0);
                    let inf = k(self, f64::INFINITY);
                    let z = self.fzero(ft);
                    let aa = self.b.ins().fabs(a);
                    let ab = self.b.ins().fabs(b);
                    let ai = self.b.ins().fcmp(FloatCC::Equal, aa, inf);
                    let bi = self.b.ins().fcmp(FloatCC::Equal, ab, inf);
                    let a0 = self.b.ins().fcmp(FloatCC::Equal, a, z);
                    let b0 = self.b.ins().fcmp(FloatCC::Equal, b, z);
                    let s1 = self.b.ins().band(ai, b0);
                    let s2 = self.b.ins().band(a0, bi);
                    let sp = self.b.ins().bor(s1, s2);
                    self.b.ins().select(sp, c0, r)
                }
            };
            out.push(v);
        }
        self.put_lanes(rd, &out);
        Ok(())
    }
    fn vint(&mut self, op: IOp, size: u8, q: bool, rd: u8, rn: u8, rm: u8) -> R<()> {
        let t = [I8, I16, I32, I64][size as usize];
        let n = (if q { 16 } else { 8 }) >> size;
        // the whole-vector forms Cranelift has
        let simd = match op {
            IOp::Add | IOp::Sub | IOp::Cmeq | IOp::Cmgt | IOp::Cmhi | IOp::Smax | IOp::Smin | IOp::Umax | IOp::Umin => size < 3 || matches!(op, IOp::Add | IOp::Sub | IOp::Cmeq | IOp::Cmgt),
            IOp::Mul | IOp::Mla | IOp::Mls => size == 1 || size == 2,
            _ => false,
        };
        if simd {
            let vt = Self::vty(size);
            let (oa, ob) = (self.vaddr(rn), self.vaddr(rm));
            let a = self.cld(vt, oa);
            let b = self.cld(vt, ob);
            let r = match op {
                IOp::Add => self.b.ins().iadd(a, b),
                IOp::Sub => self.b.ins().isub(a, b),
                IOp::Cmeq => self.b.ins().icmp(IntCC::Equal, a, b),
                IOp::Cmgt => self.b.ins().icmp(IntCC::SignedGreaterThan, a, b),
                IOp::Cmhi => self.b.ins().icmp(IntCC::UnsignedGreaterThan, a, b),
                IOp::Smax => self.b.ins().smax(a, b),
                IOp::Smin => self.b.ins().smin(a, b),
                IOp::Umax => self.b.ins().umax(a, b),
                IOp::Mul => self.b.ins().imul(a, b),
                IOp::Mla | IOp::Mls => {
                    let p = self.b.ins().imul(a, b);
                    let od = self.vaddr(rd);
                    let d = self.cld(vt, od);
                    if op == IOp::Mla {
                        self.b.ins().iadd(d, p)
                    } else {
                        self.b.ins().isub(d, p)
                    }
                }
                _ => self.b.ins().umin(a, b),
            };
            let od = self.vaddr(rd);
            self.cst(r, od);
            self.hi0(q, rd);
            return Ok(());
        }
        let bw = 8 << size;
        let mut out = vec![];
        for i in 0..n as u32 {
            let a = self.lane(rn, size, i);
            let b = self.lane(rm, size, i);
            let cmp = |fx: &mut Self, cc: IntCC, x: Value, y: Value| {
                let c = fx.b.ins().icmp(cc, x, y);
                fx.mask_of8(c, t)
            };
            let v = match op {
                IOp::Cmeq => cmp(self, IntCC::Equal, a, b),
                IOp::Cmtst => {
                    let x = self.b.ins().band(a, b);
                    let z = self.iconst(t, 0);
                    cmp(self, IntCC::NotEqual, x, z)
                }
                IOp::Cmgt => cmp(self, IntCC::SignedGreaterThan, a, b),
                IOp::Cmge => cmp(self, IntCC::SignedGreaterThanOrEqual, a, b),
                IOp::Cmhi => cmp(self, IntCC::UnsignedGreaterThan, a, b),
                IOp::Cmhs => cmp(self, IntCC::UnsignedGreaterThanOrEqual, a, b),
                IOp::Eqz | IOp::Gtz | IOp::Gez | IOp::Ltz | IOp::Lez => {
                    let z = self.iconst(t, 0);
                    let cc = match op {
                        IOp::Eqz => IntCC::Equal,
                        IOp::Gtz => IntCC::SignedGreaterThan,
                        IOp::Gez => IntCC::SignedGreaterThanOrEqual,
                        IOp::Ltz => IntCC::SignedLessThan,
                        _ => IntCC::SignedLessThanOrEqual,
                    };
                    cmp(self, cc, a, z)
                }
                IOp::Neg => self.b.ins().ineg(a),
                IOp::Abs => self.b.ins().iabs(a),
                IOp::Not => self.b.ins().bnot(a),
                IOp::Mul => self.b.ins().imul(a, b),
                IOp::Add => self.b.ins().iadd(a, b),
                IOp::Sub => self.b.ins().isub(a, b),
                IOp::Cnt => self.b.ins().popcnt(a),
                IOp::Smax => self.b.ins().smax(a, b),
                IOp::Umax => self.b.ins().umax(a, b),
                IOp::Smin => self.b.ins().smin(a, b),
                IOp::Umin => self.b.ins().umin(a, b),
                IOp::Mla | IOp::Mls => {
                    let d = self.lane(rd, size, i);
                    let p = self.b.ins().imul(a, b);
                    if op == IOp::Mla {
                        self.b.ins().iadd(d, p)
                    } else {
                        self.b.ins().isub(d, p)
                    }
                }
                IOp::Sabd | IOp::Uabd | IOp::Saba | IOp::Uaba => {
                    let gt = self.b.ins().icmp(if matches!(op, IOp::Sabd | IOp::Saba) { IntCC::SignedGreaterThan } else { IntCC::UnsignedGreaterThan }, a, b);
                    let d1 = self.b.ins().isub(a, b);
                    let d2 = self.b.ins().isub(b, a);
                    let d = self.b.ins().select(gt, d1, d2);
                    if matches!(op, IOp::Saba | IOp::Uaba) {
                        let acc = self.lane(rd, size, i);
                        self.b.ins().iadd(acc, d)
                    } else {
                        d
                    }
                }
                IOp::Uqadd | IOp::Uqsub | IOp::Sqadd | IOp::Sqsub if size == 3 => {
                    let signed = matches!(op, IOp::Sqadd | IOp::Sqsub);
                    let (x, y) = if signed { (self.b.ins().sextend(I128, a), self.b.ins().sextend(I128, b)) } else { (self.b.ins().uextend(I128, a), self.b.ins().uextend(I128, b)) };
                    let r = if matches!(op, IOp::Uqadd | IOp::Sqadd) { self.b.ins().iadd(x, y) } else { self.b.ins().isub(x, y) };
                    let (lo, hi): (i128, i128) = if signed { (i64::MIN as i128, i64::MAX as i128) } else { (0, u64::MAX as i128) };
                    let mk = |fx: &mut Self, v: i128| {
                        let l = fx.iconst(I64, v as i64);
                        let h = fx.iconst(I64, (v >> 64) as i64);
                        fx.b.ins().iconcat(l, h)
                    };
                    let lo = mk(self, lo);
                    let hi = mk(self, hi);
                    let r = self.b.ins().smax(r, lo);
                    let r = self.b.ins().smin(r, hi);
                    self.b.ins().ireduce(I64, r)
                }
                IOp::Uqadd | IOp::Uqsub | IOp::Sqadd | IOp::Sqsub if size < 3 => {
                    let signed = matches!(op, IOp::Sqadd | IOp::Sqsub);
                    let (x, y) = if signed { (self.b.ins().sextend(I64, a), self.b.ins().sextend(I64, b)) } else { (self.b.ins().uextend(I64, a), self.b.ins().uextend(I64, b)) };
                    let r = if matches!(op, IOp::Uqadd | IOp::Sqadd) { self.b.ins().iadd(x, y) } else { self.b.ins().isub(x, y) };
                    let (lo, hi) = if signed { (-(1i64 << (bw - 1)), (1i64 << (bw - 1)) - 1) } else { (0, (1i64 << bw) - 1) };
                    let lo = self.iconst(I64, lo);
                    let hi = self.iconst(I64, hi);
                    let r = self.b.ins().smax(r, lo);
                    let r = self.b.ins().smin(r, hi);
                    self.b.ins().ireduce(t, r)
                }
                IOp::Ushl | IOp::Sshl => {
                    // the shift is the low byte of b, signed; out of range shifts give 0 (or the sign)
                    let sh = self.b.ins().ireduce(I8, b);
                    let sh = self.b.ins().sextend(I32, sh);
                    let zero = self.iconst(t, 0);
                    let nsh = self.b.ins().ineg(sh);
                    let bwv = self.iconst(I32, bw as i64);
                    let l = self.b.ins().ishl(a, sh);
                    let lbig = self.b.ins().icmp(IntCC::SignedGreaterThanOrEqual, sh, bwv);
                    let l = self.b.ins().select(lbig, zero, l);
                    let rbig = self.b.ins().icmp(IntCC::SignedGreaterThanOrEqual, nsh, bwv);
                    let r = if op == IOp::Ushl {
                        let r = self.b.ins().ushr(a, nsh);
                        self.b.ins().select(rbig, zero, r)
                    } else {
                        let m = self.iconst(I32, bw as i64 - 1);
                        let n2 = self.b.ins().select(rbig, m, nsh);
                        self.b.ins().sshr(a, n2)
                    };
                    let zi = self.iconst(I32, 0);
                    let pos = self.b.ins().icmp(IntCC::SignedGreaterThanOrEqual, sh, zi);
                    self.b.ins().select(pos, l, r)
                }
                _ => return Err(format!("VInt {op:?}")),
            };
            out.push(v);
        }
        self.put_lanes(rd, &out);
        Ok(())
    }

    /// write lanes to c->v[rd] from byte `start`; the rest zero, or rd's old bytes when `keep`
    fn put_lanes_ex(&mut self, rd: u8, vals: &[Value], start: i32, keep: bool) {
        let ss = self.b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 16, 4));
        let o = self.vaddr(rd);
        for k in [0, 8] {
            let v = if keep { self.cld(I64, o + k) } else { self.iconst(I64, 0) };
            self.b.ins().stack_store(I64, v, ss, k);
        }
        let mut off = start;
        for &v in vals {
            let w = self.b.func.dfg.value_type(v).bytes() as i32;
            self.b.ins().stack_store(I64, v, ss, off);
            off += w;
        }
        let lo = self.b.ins().stack_load(I64, I64, ss, 0);
        let hi = self.b.ins().stack_load(I64, I64, ss, 8);
        self.cst(lo, o);
        self.cst(hi, o + 8);
    }
    fn ext(&mut self, v: Value, t: Type, signed: bool) -> Value {
        if self.b.func.dfg.value_type(v) == t {
            v
        } else if signed {
            self.b.ins().sextend(t, v)
        } else {
            self.b.ins().uextend(t, v)
        }
    }
    fn narrow_to(&mut self, v: Value, t: Type) -> Value {
        if self.b.func.dfg.value_type(v) == t {
            v
        } else {
            self.b.ins().ireduce(t, v)
        }
    }
    fn wb_reg(&mut self, rn: u8, a: Value, wb: Option<u8>, imm: i64) {
        match wb {
            None => {}
            Some(31) => {
                let n = self.b.ins().iadd_imm(a, imm);
                self.setx(rn, n)
            }
            Some(rm) => {
                let m = self.x(rm);
                let n = self.b.ins().iadd(a, m);
                self.setx(rn, n)
            }
        }
    }
    fn vecmore(&mut self, ins: &Insn) -> R<bool> {
        use Insn::*;
        let lt = |size: u8| [I8, I16, I32, I64][size as usize];
        match *ins {
            VShr { signed, rnd: false, acc, size, q, sh, rd, rn } if (sh as u32) < (8u32 << size) => {
                let vt = Self::vty(size);
                let (on, od) = (self.vaddr(rn), self.vaddr(rd));
                let a = self.cld(vt, on);
                let mut r = if signed { self.b.ins().sshr_imm(a, sh as i64) } else { self.b.ins().ushr_imm(a, sh as i64) };
                if acc {
                    let d = self.cld(vt, od);
                    r = self.b.ins().iadd(d, r);
                }
                self.cst(r, od);
                self.hi0(q, rd);
            }
            VShr { signed, rnd, acc, size, q, sh, rd, rn } => {
                let n = (if q { 16u32 } else { 8 }) >> size;
                let t = lt(size);
                let wt = if size == 3 { I128 } else { I64 };
                let mut out = vec![];
                for i in 0..n {
                    let a = self.lane(rn, size, i);
                    let mut w = self.ext(a, wt, signed);
                    if rnd {
                        let one = if wt == I128 {
                            let k = self.iconst(I64, 1);
                            let k = self.b.ins().uextend(I128, k);
                            self.b.ins().ishl_imm(k, sh as i64 - 1)
                        } else {
                            self.iconst(I64, 1i64 << (sh - 1))
                        };
                        w = self.b.ins().iadd(w, one);
                    }
                    let r = if signed { self.b.ins().sshr_imm(w, sh as i64) } else { self.b.ins().ushr_imm(w, sh as i64) };
                    let mut r = self.narrow_to(r, t);
                    if acc {
                        let d = self.lane(rd, size, i);
                        r = self.b.ins().iadd(d, r);
                    }
                    out.push(r);
                }
                self.put_lanes(rd, &out);
            }
            VShl { size, q, imm, rd, rn } if (imm as u32) < (8u32 << size) => {
                let vt = Self::vty(size);
                let (on, od) = (self.vaddr(rn), self.vaddr(rd));
                let a = self.cld(vt, on);
                let r = self.b.ins().ishl_imm(a, imm as i64);
                self.cst(r, od);
                self.hi0(q, rd);
            }
            VShl { size, q, imm, rd, rn } => {
                let n = (if q { 16u32 } else { 8 }) >> size;
                let mut out = vec![];
                for i in 0..n {
                    let a = self.lane(rn, size, i);
                    out.push(self.b.ins().ishl_imm(a, imm as i64));
                }
                self.put_lanes(rd, &out);
            }
            Xtn { hi, size, sh, rnd, rd, rn } => {
                let n = 8u32 >> size;
                let dt = lt(size);
                let wt = if rnd && size == 2 { I128 } else { I64 };
                let mut out = vec![];
                for i in 0..n {
                    let a = self.lane(rn, size + 1, i);
                    let mut w = self.ext(a, wt, false);
                    if rnd {
                        let one = if wt == I128 {
                            let k = self.iconst(I64, 1);
                            let k = self.b.ins().uextend(I128, k);
                            self.b.ins().ishl_imm(k, sh as i64 - 1)
                        } else {
                            self.iconst(I64, 1i64 << (sh - 1))
                        };
                        w = self.b.ins().iadd(w, one);
                    }
                    let r = if sh == 0 { w } else { self.b.ins().ushr_imm(w, sh as i64) };
                    out.push(self.narrow_to(r, dt));
                }
                let start = if hi { 8 } else { 0 };
                self.put_lanes_ex(rd, &out, start, hi);
            }
            VLong { op, u, hi, size, rd, rn, rm, idx } => {
                let n = 8u32 >> size;
                let base = if hi { n } else { 0 };
                let bw = 8 << size;
                let (nt, wt) = (lt(size), lt(size + 1));
                let mut out = vec![];
                if op == 4 || op == 6 {
                    for i in 0..n {
                        let a = self.lane(rn, size + 1, i);
                        let b = self.lane(rm, size + 1, i);
                        let (a, b) = (self.ext(a, I128, false), self.ext(b, I128, false));
                        let mut r = if op == 4 { self.b.ins().iadd(a, b) } else { self.b.ins().isub(a, b) };
                        if u {
                            let k = self.iconst(I64, 1);
                            let k = self.b.ins().uextend(I128, k);
                            let k = self.b.ins().ishl_imm(k, bw as i64 - 1);
                            r = self.b.ins().iadd(r, k);
                        }
                        let r = self.b.ins().ushr_imm(r, bw as i64);
                        out.push(self.narrow_to(r, nt));
                    }
                    let start = if hi { 8 } else { 0 };
                    self.put_lanes_ex(rd, &out, start, hi);
                    return Ok(true);
                }
                for i in 0..n {
                    let a = if op == 1 || op == 3 {
                        self.lane(rn, size + 1, i)
                    } else {
                        let x = self.lane(rn, size, base + i);
                        self.ext(x, wt, !u)
                    };
                    let b = {
                        let x = if idx != 255 { self.lane(rm, size, idx as u32) } else { self.lane(rm, size, base + i) };
                        self.ext(x, wt, !u)
                    };
                    let abd = |fx: &mut Self| {
                        let gt = fx.b.ins().icmp(if u { IntCC::UnsignedGreaterThan } else { IntCC::SignedGreaterThan }, a, b);
                        let d1 = fx.b.ins().isub(a, b);
                        let d2 = fx.b.ins().isub(b, a);
                        fx.b.ins().select(gt, d1, d2)
                    };
                    let r = match op {
                        0 | 1 => self.b.ins().iadd(a, b),
                        2 | 3 => self.b.ins().isub(a, b),
                        5 => {
                            let d = abd(self);
                            let acc = self.lane(rd, size + 1, i);
                            self.b.ins().iadd(acc, d)
                        }
                        7 => abd(self),
                        8 | 10 => {
                            let p = self.b.ins().imul(a, b);
                            let acc = self.lane(rd, size + 1, i);
                            if op == 8 {
                                self.b.ins().iadd(acc, p)
                            } else {
                                self.b.ins().isub(acc, p)
                            }
                        }
                        _ => self.b.ins().imul(a, b),
                    };
                    out.push(r);
                }
                self.put_lanes(rd, &out);
            }
            VPerm { op, size, q, rd, rn, rm } => {
                let n = (if q { 16usize } else { 8 }) >> size;
                let mut out = vec![];
                for i in 0..n {
                    let (reg, k) = match op {
                        1 | 5 => {
                            let o = (op == 5) as usize;
                            if i < n / 2 {
                                (rn, 2 * i + o)
                            } else {
                                (rm, 2 * (i - n / 2) + o)
                            }
                        }
                        2 | 6 => {
                            let o = (op == 6) as usize;
                            (if i % 2 == 0 { rn } else { rm }, (i & !1) + o)
                        }
                        _ => {
                            let base = if op == 7 { n / 2 } else { 0 };
                            (if i % 2 == 0 { rn } else { rm }, base + i / 2)
                        }
                    };
                    out.push(self.lane(reg, size, k as u32));
                }
                self.put_lanes(rd, &out);
            }
            Across { op, size, q, rd, rn } => {
                let n = (if q { 16u32 } else { 8 }) >> size;
                let t = lt(size);
                if op == 5 || op == 6 {
                    let wt = lt(size + 1);
                    let mut acc = self.iconst(wt, 0);
                    for i in 0..n {
                        let x = self.lane(rn, size, i);
                        let x = self.ext(x, wt, op == 5);
                        acc = self.b.ins().iadd(acc, x);
                    }
                    self.vset(rd, acc);
                    return Ok(true);
                }
                let mut acc = self.lane(rn, size, 0);
                for i in 1..n {
                    let x = self.lane(rn, size, i);
                    acc = match op {
                        0 => self.b.ins().umax(acc, x),
                        1 => self.b.ins().umin(acc, x),
                        2 => self.b.ins().smax(acc, x),
                        3 => self.b.ins().smin(acc, x),
                        _ => self.b.ins().iadd(acc, x),
                    };
                }
                let _ = t;
                self.vset(rd, acc);
            }
            FPair { op, sz, rd, rn } => {
                let t = self.ftype(sz)?;
                let _ = t;
                let (a, b) = (self.flane(rn, sz, 0), self.flane(rn, sz, 1));
                let r = match op {
                    0 => self.b.ins().fadd(a, b),
                    1 => self.fmaxnm(a, b, true),
                    2 => self.fmaxnm(a, b, false),
                    3 => self.b.ins().fmax(a, b),
                    _ => self.b.ins().fmin(a, b),
                };
                self.vset(rd, r);
            }
            VMulE { op, size, q, rd, rn, rm, idx } => {
                let n = (if q { 16u32 } else { 8 }) >> size;
                let e = self.lane(rm, size, idx as u32);
                let mut out = vec![];
                for i in 0..n {
                    let a = self.lane(rn, size, i);
                    let p = self.b.ins().imul(a, e);
                    out.push(match op {
                        IOp::Mla => {
                            let d = self.lane(rd, size, i);
                            self.b.ins().iadd(d, p)
                        }
                        IOp::Mls => {
                            let d = self.lane(rd, size, i);
                            self.b.ins().isub(d, p)
                        }
                        _ => p,
                    });
                }
                self.put_lanes(rd, &out);
            }
            VOrrI { q, bic, rd, imm } => {
                let o = self.vaddr(rd);
                for (k, on) in [(0, true), (8, q)] {
                    if !on {
                        let z = self.iconst(I64, 0);
                        self.cst(z, o + k);
                        continue;
                    }
                    let d = self.cld(I64, o + k);
                    let r = if bic { self.b.ins().band_imm(d, !imm as i64) } else { self.b.ins().bor_imm(d, imm as i64) };
                    self.cst(r, o + k);
                }
            }
            LdMul { store, selem, rpt, size, q, rt, rn, wb } => {
                let eb = 1u32 << size;
                let ne = (if q { 16u32 } else { 8 }) >> size;
                let total = (selem as u32) * (rpt as u32) * (if q { 16 } else { 8 });
                let a = self.x(rn);
                let t = lt(size);
                let mut regs: Vec<(u8, Vec<Value>)> = vec![];
                for rr in 0..rpt as u32 {
                    for s in 0..selem as u32 {
                        let reg = (rt as u32 + rr + s) % 32;
                        let mut vals = vec![];
                        for e in 0..ne {
                            let off = ((rr * ne + e) * selem as u32 * eb + s * eb) as i32;
                            if store {
                                let v = self.lane(reg as u8, size, e);
                                self.b.ins().store(guest(), v, a, off);
                            } else {
                                vals.push(self.b.ins().load(t, guest(), a, off));
                            }
                        }
                        if !store {
                            regs.push((reg as u8, vals));
                        }
                    }
                }
                for (reg, vals) in regs {
                    self.put_lanes(reg, &vals);
                }
                self.wb_reg(rn, a, wb, total as i64);
            }
            LdRep { selem, size, q, rt, rn, wb } => {
                let eb = 1u32 << size;
                let ne = (if q { 16u32 } else { 8 }) >> size;
                let a = self.x(rn);
                let t = lt(size);
                let mut vals = vec![];
                for s in 0..selem as u32 {
                    vals.push(self.b.ins().load(t, guest(), a, (s * eb) as i32));
                }
                for s in 0..selem as u32 {
                    let l = vec![vals[s as usize]; ne as usize];
                    self.put_lanes(((rt as u32 + s) % 32) as u8, &l);
                }
                self.wb_reg(rn, a, wb, (selem as u32 * eb) as i64);
            }
            Tbl { q, len, tbx, rd, rn, rm } => {
                let n = if q { 16u32 } else { 8 };
                let ss = self.b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 64, 4));
                for k in 0..len as u32 {
                    let o = self.vaddr(((rn as u32 + k) % 32) as u8);
                    for h in [0, 8] {
                        let v = self.cld(I64, o + h);
                        self.b.ins().stack_store(I64, v, ss, (16 * k) as i32 + h);
                    }
                }
                let base = self.b.ins().stack_addr(I64, ss, 0);
                let lim = self.iconst(I8, 16 * len as i64);
                let mut out = vec![];
                for i in 0..n {
                    let x = self.lane(rm, 0, i);
                    let inr = self.b.ins().icmp(IntCC::UnsignedLessThan, x, lim);
                    // keep the load inside the table even when the index is out of range
                    let z = self.iconst(I8, 0);
                    let xi = self.b.ins().select(inr, x, z);
                    let xi = self.b.ins().uextend(I64, xi);
                    let p = self.b.ins().iadd(base, xi);
                    let v = self.b.ins().load(I8, trusted(), p, 0);
                    let miss = if tbx { self.lane(rd, 0, i) } else { self.iconst(I8, 0) };
                    out.push(self.b.ins().select(inr, v, miss));
                }
                self.put_lanes(rd, &out);
            }
            VPairI { op, size, q, rd, rn, rm } => {
                let n = (if q { 16u32 } else { 8 }) >> size;
                let h = n / 2;
                let mut out = vec![];
                for i in 0..n {
                    let k = 2 * (i % h);
                    let reg = if i < h { rn } else { rm };
                    let x = self.lane(reg, size, k);
                    let y = self.lane(reg, size, k + 1);
                    out.push(match op {
                        0 => self.b.ins().iadd(x, y),
                        1 => self.b.ins().smax(x, y),
                        2 => self.b.ins().umax(x, y),
                        3 => self.b.ins().smin(x, y),
                        _ => self.b.ins().umin(x, y),
                    });
                }
                self.put_lanes(rd, &out);
            }
            AddLp { u, acc, size, q, rd, rn } => {
                let n = (if q { 16u32 } else { 8 }) >> (size + 1);
                let wt = lt(size + 1);
                let mut out = vec![];
                for i in 0..n {
                    let a = self.lane(rn, size, 2 * i);
                    let b = self.lane(rn, size, 2 * i + 1);
                    let (a, b) = (self.ext(a, wt, !u), self.ext(b, wt, !u));
                    let mut r = self.b.ins().iadd(a, b);
                    if acc {
                        let d = self.lane(rd, size + 1, i);
                        r = self.b.ins().iadd(d, r);
                    }
                    out.push(r);
                }
                self.put_lanes(rd, &out);
            }
            Sha3 { op, rd, rn, rm, ra } => {
                let mut out = vec![];
                for k in 0..2 {
                    let n = self.lane(rn, 3, k);
                    let m = self.lane(rm, 3, k);
                    out.push(match op {
                        0 => {
                            let a = self.lane(ra, 3, k);
                            let x = self.b.ins().bxor(n, m);
                            self.b.ins().bxor(x, a)
                        }
                        1 => {
                            let a = self.lane(ra, 3, k);
                            let x = self.b.ins().band_not(m, a);
                            self.b.ins().bxor(n, x)
                        }
                        2 => {
                            let r = self.b.ins().rotl_imm(m, 1);
                            self.b.ins().bxor(n, r)
                        }
                        _ => {
                            let x = self.b.ins().bxor(n, m);
                            if ra == 0 {
                                x
                            } else {
                                self.b.ins().rotr_imm(x, ra as i64)
                            }
                        }
                    });
                }
                self.put_lanes(rd, &out);
            }
            Dot { u, q, rd, rn, rm, idx } => {
                let n = if q { 4u32 } else { 2 };
                let mut out = vec![];
                for i in 0..n {
                    let mut s = self.lane(rd, 2, i);
                    for k in 0..4 {
                        let j = if idx == 255 { i } else { idx as u32 };
                        let a = self.lane(rn, 0, 4 * i + k);
                        let b = self.lane(rm, 0, 4 * j + k);
                        let (a, b) = (self.ext(a, I32, !u), self.ext(b, I32, !u));
                        let p = self.b.ins().imul(a, b);
                        s = self.b.ins().iadd(s, p);
                    }
                    out.push(s);
                }
                self.put_lanes(rd, &out);
            }
            AddpD { rd, rn } => {
                let a = self.lane(rn, 3, 0);
                let b = self.lane(rn, 3, 1);
                let s = self.b.ins().iadd(a, b);
                self.vset(rd, s);
            }
            Fcvtn { hi, rd, rn } => {
                let a = self.flane(rn, 1, 0);
                let b = self.flane(rn, 1, 1);
                let a = self.b.ins().fdemote(F32, a);
                let b = self.b.ins().fdemote(F32, b);
                let a = self.b.ins().bitcast(I32, MemFlagsData::new(), a);
                let b = self.b.ins().bitcast(I32, MemFlagsData::new(), b);
                self.put_lanes_ex(rd, &[a, b], if hi { 8 } else { 0 }, hi);
            }
            Fcvtl { hi, rd, rn } => {
                let k = if hi { 2 } else { 0 };
                let a = self.flane(rn, 0, k);
                let b = self.flane(rn, 0, k + 1);
                let a = self.b.ins().fpromote(F64, a);
                let b = self.b.ins().fpromote(F64, b);
                let a = self.b.ins().bitcast(I64, MemFlagsData::new(), a);
                let b = self.b.ins().bitcast(I64, MemFlagsData::new(), b);
                self.put_lanes(rd, &[a, b]);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    // ---- the unit

    fn body(&mut self) -> R<()> {
        if crate::lift::probe_pcs().iter().any(|a| self.u.addrs.binary_search(a).is_ok()) {
            return Err("probe".into());
        }
        self.lf.live = self.lf.live_addrs(self.u);
        for s in 0..32 {
            self.vv[s] = self.b.declare_var(I8X16);
        }
        for s in 0..32 {
            self.x[s] = self.b.declare_var(I64);
        }
        for k in 0..4 {
            self.f[k] = self.b.declare_var(I8);
        }
        self.fw = self.b.declare_var(I64);
        let entry = self.b.create_block();
        self.b.append_block_params_for_function_params(entry);
        self.b.switch_to_block(entry);
        self.c = self.b.block_params(entry)[0];
        let e = self.b.block_params(entry)[1];
        self.reload();
        let z = self.iconst(I8, 0);
        for k in 0..4 {
            self.b.def_var(self.f[k], z);
        }
        let z = self.iconst(I64, 0);
        self.b.def_var(self.fw, z);
        self.fload();
        // blocks for every label, entry and in-unit branch target
        let u = self.u;
        for &a in u.labels.iter().chain(u.entries.iter()) {
            self.label(a);
        }
        for &a in &u.addrs {
            let t = match self.lf.p.insns[&a].1 {
                Insn::B { off } | Insn::Bcond { off, .. } | Insn::Cbz { off, .. } | Insn::Tbz { off, .. } => Some((a as i64 + off) as u64),
                _ => None,
            };
            if let Some(t) = t {
                if self.lf.p.unit_of.get(&t) == Some(&u.id) {
                    self.label(t);
                }
            }
        }
        // Go: entry AOT_RESUME continues at the return site in CJMP(c) (the runtime's dispatch of a branch to it)
        if let Some(rs) = self.lf.p.resume.get(u.id).filter(|r| !r.is_empty()).cloned() {
            let resume = self.b.create_block();
            let normal = self.b.create_block();
            let is = self.b.ins().icmp_imm(IntCC::Equal, e, 0xffff_ffffu32 as i64);
            self.b.ins().brif(is, resume, &[], normal, &[]);
            self.b.switch_to_block(resume);
            let t = self.b.ins().load(I64, trusted(), self.c, -16);
            let base = self.img(self.lf.m.base);
            let off = self.b.ins().isub(t, base);
            let bad = self.b.create_block();
            let mut sw = Switch::new();
            for &a in &rs {
                let blk = self.label(a);
                sw.set_entry((a - self.lf.m.base) as u128, blk);
            }
            sw.emit(&mut self.b, off, bad);
            self.b.switch_to_block(bad);
            let c = self.c;
            self.rt("aot_bad_resume", &[c]);
            self.ret();
            self.b.switch_to_block(normal);
        }
        if u.entries.len() > 1 {
            let mut sw = Switch::new();
            for (k, &s) in u.entries.iter().enumerate() {
                let blk = self.label(s);
                sw.set_entry(k as u128, blk);
            }
            let first = self.label(u.entries[0]);
            sw.emit(&mut self.b, e, first);
        } else {
            let first = self.label(u.entries[0]);
            self.b.ins().jump(first, &[]);
        }
        self.terminated = true;
        self.dead();
        let mut prev: Option<u64> = None;
        for &a in &u.addrs {
            if let Some(pv) = prev {
                if pv + 4 != a && !self.terminated {
                    self.fell(pv);
                }
            }
            if let Some(&blk) = self.labels.get(&a) {
                self.switch_to(blk);
            }
            let (word, ins) = self.lf.p.insns[&a];
            self.insn(a, word, &ins).map_err(|e| format!("{e} at {a:x}"))?;
            prev = Some(a);
        }
        if let Some(pv) = prev {
            if !self.terminated {
                self.fell(pv);
            }
        }
        if !self.terminated {
            self.ret();
        }
        Ok(())
    }
    fn fell(&mut self, pv: u64) {
        self.sync();
        let a = self.iconst(I64, pv as i64);
        self.rt("aot_fell", &[self.c, a]);
        self.ret();
        self.dead();
    }

    fn insn(&mut self, pc: u64, word: u32, ins: &Insn) -> R<()> {
        if let Some(&n) = self.lf.wide.get(&pc) {
            let n = self.iconst(I64, n as i64);
            self.cst(n, OFF_XWORDS);
        }
        use Insn::*;
        match *ins {
            Adr { rd, imm } => {
                let v = match self.code_ref(pc) {
                    Some(v) => v,
                    None => self.img((pc as i64 + imm) as u64),
                };
                self.setx(rd, v)
            }
            Adrp { rd, imm } => {
                let v = self.img(((pc & !0xfff) as i64 + imm) as u64);
                self.setx(rd, v)
            }
            AddSubImm { set: false, rd, .. } if self.lf.code_target(pc).is_some() => {
                let v = self.code_ref(pc).unwrap();
                self.setx(rd, v)
            }
            AddSubImm { sf, sub, set, rd, rn, imm } => {
                let a = self.rv(sf, rn);
                let t = if sf { I64 } else { I32 };
                let b = self.iconst(t, imm as i64);
                let r = match (set, sub) {
                    (true, true) => self.subs(a, b),
                    (true, false) => self.adds(a, b),
                    (false, true) => self.b.ins().isub(a, b),
                    (false, false) => self.b.ins().iadd(a, b),
                };
                self.setr(sf, rd, r)
            }
            AddSubSh { sf, sub, set, rd, rn, rm, sh, amt } => {
                let m = self.rv(sf, rm);
                let b = self.shifted(sf, m, sh, amt);
                let a = self.rv(sf, rn);
                let r = match (set, sub) {
                    (true, true) => self.subs(a, b),
                    (true, false) => self.adds(a, b),
                    (false, true) => self.b.ins().isub(a, b),
                    (false, false) => self.b.ins().iadd(a, b),
                };
                self.setr(sf, rd, r)
            }
            AddSubExt { sf, sub, set, rd, rn, rm, ext, amt } => {
                let b = self.extended(rm, ext, amt);
                let b = self.narrow(sf, b);
                let a = self.rv(sf, rn);
                let r = match (set, sub) {
                    (true, true) => self.subs(a, b),
                    (true, false) => self.adds(a, b),
                    (false, true) => self.b.ins().isub(a, b),
                    (false, false) => self.b.ins().iadd(a, b),
                };
                self.setr(sf, rd, r)
            }
            AddSubC { sf, sub, set, rd, rn, rm } => {
                let m = self.rv(sf, rm);
                let b = if sub { self.b.ins().bnot(m) } else { m };
                let a = self.rv(sf, rn);
                let r = if set {
                    self.adcs(a, b)
                } else {
                    let t = if sf { I64 } else { I32 };
                    let c = self.flag(2);
                    let c = self.b.ins().uextend(t, c);
                    let s = self.b.ins().iadd(a, b);
                    self.b.ins().iadd(s, c)
                };
                self.setr(sf, rd, r)
            }
            LogImm { sf, op, rd, rn, imm } => {
                let a = self.rv(sf, rn);
                let t = if sf { I64 } else { I32 };
                let imm = if sf { imm as i64 } else { imm as u32 as i32 as i64 };
                let k = self.iconst(t, imm);
                let r = match op {
                    LogOp::And => self.b.ins().band(a, k),
                    LogOp::Orr => self.b.ins().bor(a, k),
                    LogOp::Eor => self.b.ins().bxor(a, k),
                    LogOp::Ands => {
                        let r = self.b.ins().band(a, k);
                        self.logs(r)
                    }
                };
                self.setr(sf, rd, r)
            }
            LogSh { sf, op, inv, rd, rn, rm, sh, amt } => {
                let m = self.rv(sf, rm);
                let mut b = self.shifted(sf, m, sh, amt);
                if inv {
                    b = self.b.ins().bnot(b);
                }
                let a = self.rv(sf, rn);
                let r = match op {
                    LogOp::And => self.b.ins().band(a, b),
                    LogOp::Orr => self.b.ins().bor(a, b),
                    LogOp::Eor => self.b.ins().bxor(a, b),
                    LogOp::Ands => {
                        let r = self.b.ins().band(a, b);
                        self.logs(r)
                    }
                };
                self.setr(sf, rd, r)
            }
            MovW { sf, kind, rd, imm16, hw } => {
                if sf && kind == 3 && hw == 0 {
                    if let Some(a) = crate::lift::commpage_ref(self.lf.p, self.u.id, pc, rd, imm16) {
                        let v = if a.contains("aot_cp_zero") {
                            self.data_addr(self.n.cp_zero)
                        } else {
                            let n = u64::from_str_radix(a.trim_start_matches("0x").trim_end_matches("ull"), 16).map_err(|e| e.to_string())?;
                            self.iconst(I64, n as i64)
                        };
                        self.setx(rd, v);
                        return Ok(());
                    }
                }
                let sh = hw as u32 * 16;
                let v = (imm16 as u64) << sh;
                let r = match kind {
                    0 => self.iconst(I64, !v as i64),
                    2 => self.iconst(I64, v as i64),
                    _ => {
                        let x = self.x(rd);
                        let m = self.b.ins().band_imm(x, !(0xffffu64 << sh) as i64);
                        self.b.ins().bor_imm(m, v as i64)
                    }
                };
                let r = self.narrow(sf, r);
                self.setr(sf, rd, r)
            }
            Bfm { sf, op, rd, rn, immr, imms } => self.bfm(sf, op, rd, rn, immr, imms),
            Extr { sf, rd, rn, rm, lsb } => {
                let r = if lsb == 0 {
                    self.rv(sf, rm)
                } else {
                    let m = self.rv(sf, rm);
                    let n = self.rv(sf, rn);
                    let lo = self.b.ins().ushr_imm(m, lsb as i64);
                    let hi = self.b.ins().ishl_imm(n, (if sf { 64 } else { 32 }) - lsb as i64);
                    self.b.ins().bor(lo, hi)
                };
                self.setr(sf, rd, r)
            }
            ShV { sf, sh, rd, rn, rm } => {
                // Cranelift's shifts take the amount modulo the width, as arm64 does
                let a = self.rv(sf, rn);
                let m = self.rv(sf, rm);
                let r = match sh {
                    Sh::Lsl => self.b.ins().ishl(a, m),
                    Sh::Lsr => self.b.ins().ushr(a, m),
                    Sh::Asr => self.b.ins().sshr(a, m),
                    Sh::Ror => self.b.ins().rotr(a, m),
                };
                self.setr(sf, rd, r)
            }
            Madd { sf, sub, rd, rn, rm, ra } => {
                let (n, m, a) = (self.rv(sf, rn), self.rv(sf, rm), self.rv(sf, ra));
                let p = self.b.ins().imul(n, m);
                let r = if sub { self.b.ins().isub(a, p) } else { self.b.ins().iadd(a, p) };
                self.setr(sf, rd, r)
            }
            Mull { signed, sub, rd, rn, rm, ra } => {
                let (n, m) = (self.w(rn), self.w(rm));
                let (n, m) = if signed {
                    (self.b.ins().sextend(I64, n), self.b.ins().sextend(I64, m))
                } else {
                    (self.b.ins().uextend(I64, n), self.b.ins().uextend(I64, m))
                };
                let p = self.b.ins().imul(n, m);
                let a = self.x(ra);
                let r = if sub { self.b.ins().isub(a, p) } else { self.b.ins().iadd(a, p) };
                self.setx(rd, r)
            }
            Mulh { signed, rd, rn, rm } => {
                let (n, m) = (self.x(rn), self.x(rm));
                let r = if signed { self.b.ins().smulhi(n, m) } else { self.b.ins().umulhi(n, m) };
                self.setx(rd, r)
            }
            Div { sf, signed, rd, rn, rm } => {
                let t = if sf { I64 } else { I32 };
                let (n, m) = (self.rv(sf, rn), self.rv(sf, rm));
                let zero = self.iconst(t, 0);
                let one = self.iconst(t, 1);
                let is0 = self.b.ins().icmp(IntCC::Equal, m, zero);
                let r = if signed {
                    // x / 0 = 0, MIN / -1 = MIN (arm64); Cranelift traps on both
                    let m1 = self.iconst(t, -1);
                    let isn1 = self.b.ins().icmp(IntCC::Equal, m, m1);
                    let bad = self.b.ins().bor(is0, isn1);
                    let d = self.b.ins().select(bad, one, m);
                    let q = self.b.ins().sdiv(n, d);
                    let neg = self.b.ins().ineg(n);
                    let q = self.b.ins().select(isn1, neg, q);
                    self.b.ins().select(is0, zero, q)
                } else {
                    let d = self.b.ins().select(is0, one, m);
                    let q = self.b.ins().udiv(n, d);
                    self.b.ins().select(is0, zero, q)
                };
                self.setr(sf, rd, r)
            }
            Csel { sf, op, rd, rn, rm, cond: cc } => {
                let m = self.rv(sf, rm);
                let bv = match op {
                    0 => m,
                    1 => self.b.ins().iadd_imm(m, 1),
                    2 => self.b.ins().bnot(m),
                    _ => self.b.ins().ineg(m),
                };
                let n = self.rv(sf, rn);
                let c = self.cond(cc);
                let r = self.b.ins().select(c, n, bv);
                self.setr(sf, rd, r)
            }
            Ccmp { sf, neg, imm, rn, rm, nzcv, cond: cc } => {
                let c = self.cond(cc);
                let t = if sf { I64 } else { I32 };
                let bv = if imm { self.iconst(t, rm as i64) } else { self.rv(sf, rm) };
                let a = self.rv(sf, rn);
                if neg {
                    self.adds(a, bv);
                } else {
                    self.subs(a, bv);
                }
                let mut f = [c; 4];
                for k in 0..4 {
                    let cur = self.b.use_var(self.f[k]);
                    let i = self.iconst(I8, ((nzcv >> (3 - k)) & 1) as i64);
                    f[k] = self.b.ins().select(c, cur, i);
                }
                self.set_flags(f);
                self.lazy = None;
            }
            Clz { sf, rd, rn } => {
                let v = self.rv(sf, rn);
                let r = self.b.ins().clz(v);
                self.setr(sf, rd, r)
            }
            Cls { sf, rd, rn } => {
                let v = self.rv(sf, rn);
                let r = self.b.ins().cls(v);
                self.setr(sf, rd, r)
            }
            Rbit { sf, rd, rn } => {
                let v = self.rv(sf, rn);
                let r = self.b.ins().bitrev(v);
                self.setr(sf, rd, r)
            }
            Rev { sf, rd, rn, sz } => {
                let r = match (sz, sf) {
                    (0, _) => {
                        // bytes swapped within each halfword
                        let v = self.rv(sf, rn);
                        let k = if sf { 0x00ff00ff00ff00ffu64 as i64 } else { 0x00ff00ff };
                        let lo = self.b.ins().band_imm(v, k);
                        let lo = self.b.ins().ishl_imm(lo, 8);
                        let hi = self.b.ins().ushr_imm(v, 8);
                        let hi = self.b.ins().band_imm(hi, k);
                        self.b.ins().bor(lo, hi)
                    }
                    (1, _) => {
                        let v = self.x(rn);
                        let s = self.b.ins().bswap(v);
                        self.b.ins().rotl_imm(s, 32)
                    }
                    _ => {
                        let v = self.rv(sf, rn);
                        self.b.ins().bswap(v)
                    }
                };
                self.setr(sf, rd, r)
            }
            Crc { c: castagnoli, sz, rd, rn, rm } => {
                let (n, m) = (self.w(rn), self.x(rm));
                let (s, k) = (self.iconst(I32, sz as i64), self.iconst(I32, castagnoli as i64));
                let r = self.rt("aot_crc32", &[n, m, s, k]).unwrap();
                self.setw(rd, r)
            }
            Ld { size, sext, rt, rn, addr } => {
                if size > 3 {
                    return Err("ld size".into());
                }
                let (a, wb) = self.mem_addr(rn, addr, pc);
                let v = self.gload(size, sext, a);
                self.wb(wb);
                self.setx(rt, v)
            }
            St { size, rt, rn, addr } => {
                if size > 3 {
                    return Err("st size".into());
                }
                let (a, wb) = self.mem_addr(rn, addr, pc);
                let v = self.x(rt);
                self.gstore(size, v, a, 0);
                self.wb(wb)
            }
            Ldp { sz, sx, rt, rt2, rn, off, mode } => {
                let (a, wb) = self.mem_addr(rn, Addr::Imm { off, mode }, pc);
                let n = 1i64 << sz;
                let a2 = self.b.ins().iadd_imm(a, n);
                let (v1, v2) = if sx {
                    (self.gload(2, 2, a), self.gload(2, 2, a2))
                } else {
                    (self.gload(sz, 0, a), self.gload(sz, 0, a2))
                };
                self.wb(wb);
                self.setx(rt, v1);
                self.setx(rt2, v2)
            }
            Stp { sz, rt, rt2, rn, off, mode } => {
                let (a, wb) = self.mem_addr(rn, Addr::Imm { off, mode }, pc);
                let (v1, v2) = (self.x(rt), self.x(rt2));
                self.gstore(sz, v1, a, 0);
                self.gstore(sz, v2, a, 1 << sz);
                self.wb(wb)
            }
            Ldex { size, rt, rt2, rn, pair } => {
                let a = self.x(rn);
                let f = guest();
                self.cst(a, OFF_EXCL_ADDR);
                if pair && size == 3 {
                    let v = self.b.ins().atomic_load(I128, f, a);
                    let (lo, hi) = self.b.ins().isplit(v);
                    self.cst(lo, OFF_EXCL_VAL);
                    self.cst(hi, OFF_EXCL_VAL2);
                    self.setx(rt, lo);
                    self.setx(rt2, hi);
                } else if pair {
                    let v = self.b.ins().atomic_load(I64, f, a);
                    self.cst(v, OFF_EXCL_VAL);
                    let lo = self.b.ins().ireduce(I32, v);
                    self.setw(rt, lo);
                    let hi = self.b.ins().ushr_imm(v, 32);
                    self.setx(rt2, hi);
                } else {
                    let t = [I8, I16, I32, I64][size as usize];
                    let v = self.b.ins().atomic_load(t, f, a);
                    let v = if t == I64 { v } else { self.b.ins().uextend(I64, v) };
                    self.cst(v, OFF_EXCL_VAL);
                    self.setx(rt, v);
                }
            }
            Stex { size, rs, rt, rt2, rn, pair } => {
                let a = self.x(rn);
                let ea = self.cld(I64, OFF_EXCL_ADDR);
                let same = self.b.ins().icmp(IntCC::Equal, ea, a);
                let try_ = self.b.create_block();
                let join = self.b.create_block();
                self.b.append_block_param(join, I8);
                let zero = self.iconst(I8, 0);
                let keep = (self.cache, self.vcache, self.fdirty);
                self.b.ins().brif(same, try_, &[], join, &[zero.into()]);
                self.b.switch_to_block(try_);
                let f = guest();
                let ok = if pair && size == 3 {
                    let lo = self.cld(I64, OFF_EXCL_VAL);
                    let hi = self.cld(I64, OFF_EXCL_VAL2);
                    let exp = self.b.ins().iconcat(lo, hi);
                    let (nl, nh) = (self.x(rt), self.x(rt2));
                    let nv = self.b.ins().iconcat(nl, nh);
                    let old = self.b.ins().atomic_cas(f, a, exp, nv);
                    self.b.ins().icmp(IntCC::Equal, old, exp)
                } else if pair {
                    let exp = self.cld(I64, OFF_EXCL_VAL);
                    let (lo, hi) = (self.w(rt), self.w(rt2));
                    let lo = self.b.ins().uextend(I64, lo);
                    let hi = self.b.ins().uextend(I64, hi);
                    let hi = self.b.ins().ishl_imm(hi, 32);
                    let nv = self.b.ins().bor(hi, lo);
                    let old = self.b.ins().atomic_cas(f, a, exp, nv);
                    self.b.ins().icmp(IntCC::Equal, old, exp)
                } else {
                    let t = [I8, I16, I32, I64][size as usize];
                    let exp = self.cld(t, OFF_EXCL_VAL);
                    let nv = self.x(rt);
                    let nv = if t == I64 { nv } else { self.b.ins().ireduce(t, nv) };
                    let old = self.b.ins().atomic_cas(f, a, exp, nv);
                    self.b.ins().icmp(IntCC::Equal, old, exp)
                };
                self.b.ins().jump(join, &[ok.into()]);
                self.b.switch_to_block(join);
                // what try_ loaded does not dominate the join
                (self.cache, self.vcache, self.fdirty) = keep;
                let ok = self.b.block_params(join)[0];
                let m1 = self.iconst(I64, -1);
                self.cst(m1, OFF_EXCL_ADDR);
                let nok = self.not(ok);
                let nok = self.b.ins().uextend(I32, nok);
                self.setw(rs, nok);
                self.lazy = None;
            }
            Ldar { size, rt, rn } => {
                let t = [I8, I16, I32, I64][size as usize];
                let a = self.x(rn);
                let v = self.b.ins().atomic_load(t, guest(), a);
                let v = if t == I64 { v } else { self.b.ins().uextend(I64, v) };
                self.setx(rt, v)
            }
            Stlr { size, rt, rn } => {
                let t = [I8, I16, I32, I64][size as usize];
                let a = self.x(rn);
                let v = self.x(rt);
                let v = if t == I64 { v } else { self.b.ins().ireduce(t, v) };
                self.b.ins().atomic_store(guest(), v, a);
            }
            Atomic { op, size, rs, rt, rn } => {
                let t = [I8, I16, I32, I64][size as usize];
                let a = self.x(rn);
                let v = self.x(rs);
                let v = if t == I64 { v } else { self.b.ins().ireduce(t, v) };
                let (op, v) = match op {
                    AtomOp::Add => (AtomicRmwOp::Add, v),
                    AtomOp::Clr => (AtomicRmwOp::And, self.b.ins().bnot(v)),
                    AtomOp::Eor => (AtomicRmwOp::Xor, v),
                    AtomOp::Set => (AtomicRmwOp::Or, v),
                    AtomOp::Swp => (AtomicRmwOp::Xchg, v),
                    AtomOp::Smax => (AtomicRmwOp::Smax, v),
                    AtomOp::Smin => (AtomicRmwOp::Smin, v),
                    AtomOp::Umax => (AtomicRmwOp::Umax, v),
                    AtomOp::Umin => (AtomicRmwOp::Umin, v),
                };
                let old = self.b.ins().atomic_rmw(t, guest(), op, a, v);
                let old = if t == I64 { old } else { self.b.ins().uextend(I64, old) };
                self.setx(rt, old)
            }
            Cas { size, rs, rt, rn } => {
                let t = [I8, I16, I32, I64][size as usize];
                let a = self.x(rn);
                let (e, n) = (self.x(rs), self.x(rt));
                let (e, n) = if t == I64 { (e, n) } else { (self.b.ins().ireduce(t, e), self.b.ins().ireduce(t, n)) };
                let old = self.b.ins().atomic_cas(guest(), a, e, n);
                let old = if t == I64 { old } else { self.b.ins().uextend(I64, old) };
                self.setx(rs, old)
            }
            Casp { size, rs, rt, rn } => {
                let a = self.x(rn);
                if size == 3 {
                    let (el, eh, nl, nh) = (self.x(rs), self.x(rs + 1), self.x(rt), self.x(rt + 1));
                    let e = self.b.ins().iconcat(el, eh);
                    let n = self.b.ins().iconcat(nl, nh);
                    let old = self.b.ins().atomic_cas(guest(), a, e, n);
                    let (lo, hi) = self.b.ins().isplit(old);
                    self.setx(rs, lo);
                    self.setx(rs + 1, hi);
                } else {
                    let pack = |s: &mut Self, l: u8, h: u8| {
                        let (l, h) = (s.w(l), s.w(h));
                        let l = s.b.ins().uextend(I64, l);
                        let h = s.b.ins().uextend(I64, h);
                        let h = s.b.ins().ishl_imm(h, 32);
                        s.b.ins().bor(h, l)
                    };
                    let e = pack(self, rs, rs + 1);
                    let n = pack(self, rt, rt + 1);
                    let old = self.b.ins().atomic_cas(guest(), a, e, n);
                    let lo = self.b.ins().ireduce(I32, old);
                    self.setw(rs, lo);
                    let hi = self.b.ins().ushr_imm(old, 32);
                    self.setx(rs + 1, hi);
                }
            }
            Prfm | Hint { .. } | Pac { zero: None } | MsrImm { .. } => {}
            B { off } => {
                let t = (pc as i64 + off) as u64;
                let uid = self.u.id;
                let hinted = self.lf.p.stub_import(t).filter(|_| self.lf.hints.contains_key(&pc)).and_then(|i| self.lf.hinted_bridge(uid, pc, i));
                match hinted {
                    Some(b) => {
                        self.sync();
                        self.fsave();
                        self.tail_named(&b);
                    }
                    None => self.jump_to(t, pc),
                }
                self.dead();
            }
            Bl { off } => {
                let t = (pc as i64 + off) as u64;
                let lr = self.img(pc + 4);
                self.setx(30, lr);
                let uid = self.u.id;
                match self.lf.p.stub_import(t).and_then(|i| self.lf.hinted_bridge(uid, pc, i)) {
                    Some(b) => {
                        self.sync();
                        self.fsave();
                        self.call_bridge_named(&b);
                        self.reload();
                        self.fload();
                    }
                    None => self.call_unit(t, pc),
                }
                self.eh_check(pc);
            }
            Bcond { cond: cc, off } => {
                let c = self.cond(cc);
                self.branch_if(c, (pc as i64 + off) as u64, pc);
            }
            Cbz { sf, nz, rt, off } => {
                let v = self.rv(sf, rt);
                let c = if nz { self.b.ins().icmp_imm(IntCC::NotEqual, v, 0) } else { self.b.ins().icmp_imm(IntCC::Equal, v, 0) };
                let lz = self.lazy;
                self.branch_if(c, (pc as i64 + off) as u64, pc);
                let _ = lz;
            }
            Tbz { nz, rt, bit, off } => {
                let v = self.x(rt);
                let s = self.b.ins().band_imm(v, (1u64 << bit) as i64);
                let c = if nz { self.b.ins().icmp_imm(IntCC::NotEqual, s, 0) } else { self.b.ins().icmp_imm(IntCC::Equal, s, 0) };
                self.branch_if(c, (pc as i64 + off) as u64, pc);
            }
            Br { rn } => {
                match self.lf.p.resolved.get(&pc).cloned() {
                    Some(Resolved::Import(i)) => {
                        self.sync();
                        self.fsave();
                        self.tail_bridge(i);
                    }
                    Some(Resolved::Table(ts)) => {
                        let x = self.x(rn);
                        let base = self.img(self.lf.m.base);
                        let t = self.b.ins().isub(x, base);
                        self.edge();
                        let mut sw = Switch::new();
                        let mut seen = HashSet::new();
                        for t in ts {
                            if self.lf.p.unit_of.get(&t) == Some(&self.u.id) && seen.insert(t) {
                                let blk = self.label(t);
                                sw.set_entry((t - self.lf.m.base) as u128, blk);
                            }
                        }
                        let other = self.b.create_block();
                        sw.emit(&mut self.b, t, other);
                        self.b.switch_to_block(other);
                        self.sync();
                        self.fsave();
                        let x = self.x(rn);
                        self.tail_rt("aot_icall", &[self.c, x]);
                    }
                    None => {
                        let x = self.x(rn);
                        self.sync();
                        self.fsave();
                        self.tail_rt("aot_icall", &[self.c, x]);
                    }
                }
                self.dead();
            }
            Blr { rn } => {
                let t = self.x(rn);
                let lr = self.img(pc + 4);
                self.setx(30, lr);
                let res = self.lf.p.resolved.get(&pc).cloned();
                let uid = self.u.id;
                let hinted = match res {
                    Some(Resolved::Import(i)) => self.lf.hinted_bridge(uid, pc, i),
                    _ => None,
                };
                self.sync();
                self.fsave();
                match res {
                    Some(Resolved::Import(_)) if hinted.is_some() => self.call_bridge_named(hinted.as_deref().unwrap()),
                    Some(Resolved::Import(i)) => self.import_call(i),
                    _ if self.lf.sret_indirect(self.u.id, pc) => {
                        self.rt("aot_icall_sret", &[self.c, t]);
                    }
                    _ => {
                        self.rt("aot_icall", &[self.c, t]);
                    }
                }
                self.reload();
                self.fload();
                self.eh_check(pc);
            }
            // Go programs: `ret xN` with N != 30 jumps to xN and leaves x30 alone. Go makes tail calls with it (method
            // wrappers for an embedded interface: `ldp x1, x0, [x0]; ldr x1, [x1, #m]; ret x1`); to a return site it is
            // a pending jump that the caller's frame takes. Elsewhere it stays a return: hand-written asm (dav1d) keeps
            // its own return address in x15 and returns with `ret x15`.
            Ret { rn } if rn != 30 && self.lf.p.go => {
                let x = self.x(rn);
                self.sync();
                self.fsave();
                self.tail_rt("aot_icall", &[self.c, x]);
                self.dead();
            }
            Ret { .. } => {
                self.exit_ret();
                self.dead();
            }
            Pac { zero: Some(rd) } => {
                let rn = ((word >> 5) & 31) as u8;
                let rm = ((word >> 16) & 31) as u8;
                let a = if rn == 31 { self.x(SP) } else { self.x(rn) };
                let b = self.x(rm);
                let r = self.rt("aot_pacga", &[a, b]).unwrap();
                self.setx(rd, r)
            }
            Barrier { kind, .. } => match kind {
                BarKind::Dmb | BarKind::Dsb => {
                    self.b.ins().fence();
                }
                BarKind::Isb => {}
                BarKind::Clrex => {
                    let m1 = self.iconst(I64, -1);
                    self.cst(m1, OFF_EXCL_ADDR);
                }
            },
            Mrs { rt, id } => self.mrs(pc, word, rt, id)?,
            Msr { rt, id } => self.msr(pc, word, rt, id)?,
            Sys { l, op1, crn, crm, op2, rt } => {
                if !l && op1 == 3 && crn == 7 && crm == 4 && op2 == 1 {
                    let a = self.x(rt);
                    self.rt("aot_dczva", &[a]);
                } else if !l && crn == 7 {
                } else {
                    self.unsup_call(pc, word, "sys");
                }
            }
            Exc { kind, imm } => match kind {
                ExcKind::Svc => {
                    self.sync();
                    let r = self.rt("aot_svc", &[self.c]).unwrap();
                    self.reload();
                    let c = self.b.ins().ireduce(I8, r);
                    self.touched_flags = true;
                    self.fdirty = true;
                    self.b.def_var(self.f[2], c);
                    self.repack_fw();
                    self.lazy = None;
                }
                ExcKind::Brk | ExcKind::Udf => {
                    self.sync();
                    let a = self.iconst(I64, pc as i64);
                    let k = self.iconst(I32, if kind == ExcKind::Udf { 0x10000 | imm as i64 } else { imm as i64 });
                    self.rt("aot_brk", &[self.c, a, k]);
                    self.ret();
                    self.dead();
                }
                _ => self.unsup_call(pc, word, "exc"),
            },
            Eret => self.unsup_call(pc, word, "eret"),
            Unsup(name) => self.unsup_call(pc, word, name),
            VInterp { word } => {
                self.sync();
                let w = self.iconst(I32, word as i64);
                self.rt("aot_vinterp", &[self.c, w]);
                self.reload();
            }
            Crypto { op, rd, rn, rm } => {
                self.sync();
                let a: Vec<Value> = [op, rd, rn, rm].iter().map(|&k| self.iconst(I32, k as i64)).collect();
                self.rt("aot_crypto", &[self.c, a[0], a[1], a[2], a[3]]);
                self.reload();
            }
            // ---- scalar FP and vector moves
            VLd { size, rt, rn, addr } => {
                let (a, wb) = self.mem_addr(rn, addr, pc);
                let t = [I8, I16, I32, I64, I128][size as usize];
                let v = self.b.ins().load(t, guest(), a, 0);
                self.wb(wb);
                self.vset(rt, v)
            }
            VSt { size, rt, rn, addr } => {
                let (a, wb) = self.mem_addr(rn, addr, pc);
                let t = [I8, I16, I32, I64, I128][size as usize];
                let v = self.vget(rt, t);
                self.b.ins().store(guest(), v, a, 0);
                self.wb(wb)
            }
            VLdp { sz, rt, rt2, rn, off, mode } => {
                let (a, wb) = self.mem_addr(rn, Addr::Imm { off, mode }, pc);
                let t = [I8, I16, I32, I64, I128][sz as usize];
                let v1 = self.b.ins().load(t, guest(), a, 0);
                let v2 = self.b.ins().load(t, guest(), a, 1 << sz);
                self.wb(wb);
                self.vset(rt, v1);
                self.vset(rt2, v2)
            }
            VStp { sz, rt, rt2, rn, off, mode } => {
                let (a, wb) = self.mem_addr(rn, Addr::Imm { off, mode }, pc);
                let t = [I8, I16, I32, I64, I128][sz as usize];
                let (v1, v2) = (self.vget(rt, t), self.vget(rt2, t));
                self.b.ins().store(guest(), v1, a, 0);
                self.b.ins().store(guest(), v2, a, 1 << sz);
                self.wb(wb)
            }
            Movi { q, rd, imm } => {
                let o = self.vaddr(rd);
                let v = self.iconst(I64, imm as i64);
                self.cst(v, o);
                let hi = if q { v } else { self.iconst(I64, 0) };
                self.cst(hi, o + 8);
            }
            FmovI { ftype, rd, imm } => {
                let v = match ftype {
                    3 => self.iconst(I16, imm as u16 as i64),
                    0 => self.iconst(I32, imm as u32 as i64),
                    _ => self.iconst(I64, imm as i64),
                };
                self.vset(rd, v)
            }
            FmovR { ftype, rd, rn } => {
                let t = match ftype {
                    3 => I16,
                    0 => I32,
                    _ => I64,
                };
                let v = self.vget(rn, t);
                self.vset(rd, v)
            }
            FmovToG { sf, ftype, top, rd, rn } => {
                if ftype == 3 {
                    let v = self.vget(rn, I16);
                    let v = self.b.ins().uextend(I64, v);
                    self.setx(rd, v)
                } else if top {
                    let o = self.vaddr(rn);
                    let v = self.cld(I64, o + 8);
                    self.setx(rd, v)
                } else if ftype == 0 || !sf {
                    let v = self.vget(rn, I32);
                    self.setw(rd, v)
                } else {
                    let v = self.vget(rn, I64);
                    self.setx(rd, v)
                }
            }
            FmovFromG { sf, ftype, top, rd, rn } => {
                if ftype == 3 {
                    let v = self.w(rn);
                    let v = self.b.ins().ireduce(I16, v);
                    self.vset(rd, v)
                } else if top {
                    let v = self.x(rn);
                    let o = self.vaddr(rd);
                    self.cst(v, o + 8);
                } else if ftype == 0 || !sf {
                    let v = self.w(rn);
                    self.vset(rd, v)
                } else {
                    let v = self.x(rn);
                    self.vset(rd, v)
                }
            }
            Fp1 { ftype, op, rd, rn } => {
                let t = self.ftype(ftype)?;
                let a = self.vget(rn, t);
                let r = match op {
                    1 => self.b.ins().fabs(a),
                    2 => self.b.ins().fneg(a),
                    3 => self.b.ins().sqrt(a),
                    8 => self.b.ins().nearest(a),
                    14 | 15 => self.rint_cur(a),
                    9 => self.b.ins().ceil(a),
                    10 => self.b.ins().floor(a),
                    11 => self.b.ins().trunc(a),
                    12 => self.round_away(a),
                    _ => return Err("fp1 op".into()),
                };
                self.vset(rd, r)
            }
            Fp2 { ftype, op, rd, rn, rm } => {
                let t = self.ftype(ftype)?;
                let (a, b) = (self.vget(rn, t), self.vget(rm, t));
                let r = match op {
                    0 => self.b.ins().fmul(a, b),
                    1 => self.b.ins().fdiv(a, b),
                    2 => self.b.ins().fadd(a, b),
                    3 => self.b.ins().fsub(a, b),
                    4 => self.b.ins().fmax(a, b),
                    5 => self.b.ins().fmin(a, b),
                    8 => {
                        let p = self.b.ins().fmul(a, b);
                        self.b.ins().fneg(p)
                    }
                    6 => self.fmaxnm(a, b, true),
                    7 => self.fmaxnm(a, b, false),
                    _ => return Err("fp2 op".into()),
                };
                self.vset(rd, r)
            }
            Fp3 { ftype, op, rd, rn, rm, ra } => {
                let t = self.ftype(ftype)?;
                let (a, b, acc) = (self.vget(rn, t), self.vget(rm, t), self.vget(ra, t));
                let (a, acc) = match op {
                    0 => (a, acc),
                    1 => (self.b.ins().fneg(a), acc),
                    2 => (self.b.ins().fneg(a), self.b.ins().fneg(acc)),
                    _ => (a, self.b.ins().fneg(acc)),
                };
                let r = self.fma(a, b, acc);
                self.vset(rd, r)
            }
            Fcmp { ftype: 3, rn, rm, zero, e } => {
                let h = self.lane(rn, 1, 0);
                let h = self.b.ins().uextend(I32, h);
                let a = self.rt("aot_x_h2f", &[h]).unwrap();
                let b = if zero {
                    self.b.ins().f64const(0.0)
                } else {
                    let h = self.lane(rm, 1, 0);
                    let h = self.b.ins().uextend(I32, h);
                    self.rt("aot_x_h2f", &[h]).unwrap()
                };
                self.cmpe(e, None, a, b);
                self.fcmp_flags(a, b)
            }
            Fcsel { ftype: 3, rd, rn, rm, cond: cc } => {
                let c = self.cond(cc);
                let (a, b) = (self.lane(rn, 1, 0), self.lane(rm, 1, 0));
                let r = self.b.ins().select(c, a, b);
                self.vset(rd, r)
            }
            Fcvt { from: 3, to, rd, rn } => {
                let h = self.lane(rn, 1, 0);
                let h = self.b.ins().uextend(I32, h);
                let d = self.rt("aot_x_h2f", &[h]).unwrap();
                let r = if to == 0 { self.b.ins().fdemote(F32, d) } else { d };
                self.vset(rd, r)
            }
            Fcvt { from, to: 3, rd, rn } => {
                let t = self.ftype(from)?;
                let a = self.vget(rn, t);
                let d = if t == F32 { self.b.ins().fpromote(F64, a) } else { a };
                let h = self.rt("aot_x_d2h", &[d]).unwrap();
                let h = self.b.ins().ireduce(I16, h);
                self.vset(rd, h)
            }
            Fcmp { ftype, rn, rm, zero, e } => {
                let t = self.ftype(ftype)?;
                let a = self.vget(rn, t);
                let b = if zero {
                    if t == F32 {
                        self.b.ins().f32const(0.0)
                    } else {
                        self.b.ins().f64const(0.0)
                    }
                } else {
                    self.vget(rm, t)
                };
                self.cmpe(e, None, a, b);
                self.fcmp_flags(a, b)
            }
            Fccmp { ftype, rn, rm, cond: cc, nzcv, e } => {
                let t = self.ftype(ftype)?;
                let c = self.cond(cc);
                let (a, b) = if ftype == 3 { (self.h2f(rn), self.h2f(rm)) } else { (self.vget(rn, t), self.vget(rm, t)) };
                self.cmpe(e, Some(c), a, b);
                let old: Vec<Value> = (0..4).map(|k| self.b.use_var(self.f[k])).collect();
                self.fcmp_flags(a, b);
                for k in 0..4 {
                    let cur = self.b.use_var(self.f[k]);
                    let i = self.iconst(I8, ((nzcv >> (3 - k)) & 1) as i64);
                    let v = self.b.ins().select(c, cur, i);
                    self.b.def_var(self.f[k], v);
                }
                self.fdirty = true;
                self.repack_fw();
                let _ = old;
            }
            Fcsel { ftype, rd, rn, rm, cond: cc } => {
                let t = self.ftype(ftype)?;
                let c = self.cond(cc);
                let (a, b) = (self.vget(rn, t), self.vget(rm, t));
                let r = self.b.ins().select(c, a, b);
                self.vset(rd, r)
            }
            Fcvt { from, to, rd, rn } => {
                let (ft, tt) = (self.ftype(from)?, self.ftype(to)?);
                let a = self.vget(rn, ft);
                let r = if ft == tt {
                    a
                } else if tt == F64 {
                    self.b.ins().fpromote(F64, a)
                } else {
                    self.b.ins().fdemote(F32, a)
                };
                self.vset(rd, r)
            }
            CvtFI { rd, rn, mode: 5, .. } => {
                let d = self.vget(rn, F64);
                let r = self.rt("aot_x_jcvt", &[d]).unwrap();
                let v = self.b.ins().ireduce(I32, r);
                self.setw(rd, v);
                let z = self.b.ins().ushr_imm(r, 32);
                let z = self.b.ins().ireduce(I8, z);
                let o = self.b.ins().iconst(I8, 0);
                self.set_flags([o, z, o, o]);
                self.lazy = None;
            }
            CvtFI { sf, ftype, rd, rn, signed, mode, fbits } => {
                let t = self.ftype(ftype)?;
                // as the C backend: in double, scaled, rounded, then the saturating conversion
                let mut d = if ftype == 3 {
                    self.h2f(rn)
                } else {
                    let a = self.vget(rn, t);
                    if t == F32 { self.b.ins().fpromote(F64, a) } else { a }
                };
                if fbits != 0 {
                    let k = self.b.ins().f64const((fbits as f64).exp2());
                    d = self.b.ins().fmul(d, k);
                }
                d = match mode {
                    0 => self.b.ins().nearest(d),
                    1 => self.b.ins().ceil(d),
                    2 => self.b.ins().floor(d),
                    3 => d,
                    _ => self.round_away(d),
                };
                let it = if sf { I64 } else { I32 };
                let r = if signed { self.b.ins().fcvt_to_sint_sat(it, d) } else { self.b.ins().fcvt_to_uint_sat(it, d) };
                self.setr(sf, rd, r)
            }
            CvtIF { sf, ftype: 3, rd, rn, signed, fbits } => {
                // through double, as the C backend
                let v = self.rv(sf, rn);
                let mut d = if signed { self.b.ins().fcvt_from_sint(F64, v) } else { self.b.ins().fcvt_from_uint(F64, v) };
                let k = self.b.ins().f64const((fbits as f64).exp2());
                d = self.b.ins().fdiv(d, k);
                let h = self.rt("aot_x_d2h", &[d]).unwrap();
                let h = self.b.ins().ireduce(I16, h);
                self.vset(rd, h)
            }
            CvtIF { sf, ftype, rd, rn, signed, fbits } => {
                let t = self.ftype(ftype)?;
                let v = self.rv(sf, rn);
                let mut r = if signed { self.b.ins().fcvt_from_sint(t, v) } else { self.b.ins().fcvt_from_uint(t, v) };
                if fbits != 0 {
                    let k = if t == F32 { self.b.ins().f32const((fbits as f32).exp2()) } else { self.b.ins().f64const((fbits as f64).exp2()) };
                    r = self.b.ins().fdiv(r, k);
                }
                self.vset(rd, r)
            }
            VLog { op, q, rd, rn, rm } => {
                let (on, om, od) = (self.vaddr(rn), self.vaddr(rm), self.vaddr(rd));
                let n = self.cld(I64X2, on);
                let m = self.cld(I64X2, om);
                let r = match op {
                    0 => self.b.ins().band(n, m),
                    1 => self.b.ins().band_not(n, m),
                    2 => self.b.ins().bor(n, m),
                    3 => {
                        let nm = self.b.ins().bnot(m);
                        self.b.ins().bor(n, nm)
                    }
                    4 => self.b.ins().bxor(n, m),
                    _ => {
                        let d = self.cld(I64X2, od);
                        match op {
                            5 => self.b.ins().bitselect(d, n, m),
                            6 => self.b.ins().bitselect(m, n, d),
                            _ => self.b.ins().bitselect(m, d, n),
                        }
                    }
                };
                self.cst(r, od);
                self.hi0(q, rd);
            }
            VArith { sub, size, q, rd, rn, rm } => {
                let vt = Self::vty(size);
                let (on, om, od) = (self.vaddr(rn), self.vaddr(rm), self.vaddr(rd));
                let n = self.cld(vt, on);
                let m = self.cld(vt, om);
                let r = if sub { self.b.ins().isub(n, m) } else { self.b.ins().iadd(n, m) };
                self.cst(r, od);
                self.hi0(q, rd);
            }
            VDupG { q, size, rd, rn } => {
                let t = [I8, I16, I32, I64][size as usize];
                let x = self.x(rn);
                let x = if t == I64 { x } else { self.b.ins().ireduce(t, x) };
                let v = self.b.ins().splat(Self::vty(size), x);
                let od = self.vaddr(rd);
                self.cst(v, od);
                self.hi0(q, rd);
            }
            VDupE { q, size, idx, rd, rn } => {
                let e = self.lane(rn, size, idx as u32);
                let v = self.b.ins().splat(Self::vty(size), e);
                let od = self.vaddr(rd);
                self.cst(v, od);
                self.hi0(q, rd);
            }
            DupS { size, idx, rd, rn } => {
                let e = self.lane(rn, size, idx as u32);
                self.vset(rd, e)
            }
            InsE { size, di, si, rd, rn } => {
                let e = self.lane(rn, size, si as u32);
                let o = self.lane_off(rd, size, di as u32);
                self.cst(e, o);
            }
            InsG { size, idx, rd, rn } => {
                let t = [I8, I16, I32, I64][size as usize];
                let x = self.x(rn);
                let x = if t == I64 { x } else { self.b.ins().ireduce(t, x) };
                let o = self.lane_off(rd, size, idx as u32);
                self.cst(x, o);
            }
            Umov { sf, size, idx, rd, rn, signed } => {
                let e = self.lane(rn, size, idx as u32);
                let wt = if sf { I64 } else { I32 };
                let r = if self.b.func.dfg.value_type(e) == wt {
                    e
                } else if signed {
                    self.b.ins().sextend(wt, e)
                } else {
                    self.b.ins().uextend(wt, e)
                };
                self.setr(sf, rd, r)
            }
            VExt { q, imm, rd, rn, rm } => {
                let nb = if q { 16u32 } else { 8 };
                let mut out = vec![];
                for i in 0..nb {
                    let k = imm as u32 + i;
                    let (reg, k) = if k < nb { (rn, k) } else { (rm, k - nb) };
                    out.push(self.lane(reg, 0, k));
                }
                self.put_lanes(rd, &out);
            }
            VRev { cbytes, size, q, rd, rn } => {
                let n = (if q { 16u32 } else { 8 }) >> size;
                let per = (cbytes as u32) >> size;
                let mut out = vec![];
                for i in 0..n {
                    let k = i % per;
                    out.push(self.lane(rn, size, i - k + per - 1 - k));
                }
                self.put_lanes(rd, &out);
            }
            Shll { signed, hi, size, sh, rd, rn } => {
                let n = 8u32 >> size;
                let base = if hi { n } else { 0 };
                let wt = [I16, I32, I64][size as usize];
                let mut out = vec![];
                for i in 0..n {
                    let e = self.lane(rn, size, base + i);
                    let w = if signed { self.b.ins().sextend(wt, e) } else { self.b.ins().uextend(wt, e) };
                    out.push(if sh == 0 { w } else { self.b.ins().ishl_imm(w, sh as i64) });
                }
                self.put_lanes(rd, &out);
            }
            LdLane { store, selem, size, idx, rt, rn, wb } => {
                let a = self.x(rn);
                let t = [I8, I16, I32, I64][size as usize];
                for k in 0..selem as u32 {
                    let o = self.lane_off(((rt as u32 + k) % 32) as u8, size, idx as u32);
                    let ga: i32 = (k << size) as i32;
                    if store {
                        let e = self.cld(t, o);
                        self.b.ins().store(guest(), e, a, ga);
                    } else {
                        let e = self.b.ins().load(t, guest(), a, ga);
                        self.cst(e, o);
                    }
                }
                match wb {
                    None => {}
                    Some(31) => {
                        let n = self.b.ins().iadd_imm(a, (selem as i64) << size);
                        self.setx(rn, n)
                    }
                    Some(rm) => {
                        let m = self.x(rm);
                        let n = self.b.ins().iadd(a, m);
                        self.setx(rn, n)
                    }
                }
            }
            VFp { op, sz, n, rd, rn, rm, idx } => self.vfp(op, sz, n, rd, rn, rm, idx)?,
            VInt { op, size, q, rd, rn, rm } => self.vint(op, size, q, rd, rn, rm)?,
            _ => {
                if !self.vecmore(ins)? {
                    return Err(format!("{}", kind_name(ins)));
                }
            }
        }
        Ok(())
    }

    fn unsup_call(&mut self, pc: u64, word: u32, what: &str) {
        let _ = self.lf.unsup(pc, word, what);
        self.sync();
        let (a, w, z) = (self.iconst(I64, pc as i64), self.iconst(I32, word as i64), self.iconst(I64, 0));
        self.rt("aot_unsup", &[self.c, a, w, z]);
        self.reload();
    }

    fn bfm(&mut self, sf: bool, op: u8, rd: u8, rn: u8, immr: u8, imms: u8) {
        let ds: u32 = if sf { 64 } else { 32 };
        let (r, s) = (immr as u32, imms as u32);
        let mask = |n: u32| -> u64 {
            if n >= 64 {
                !0
            } else {
                (1u64 << n) - 1
            }
        };
        let src = self.rv(sf, rn);
        let res = if op == 1 {
            let (width, lsb_src, lsb_dst) = if s >= r { (s - r + 1, r, 0) } else { (s + 1, 0, ds - r) };
            let m = mask(width) << lsb_dst;
            let m = if sf { m as i64 } else { m as u32 as i32 as i64 };
            let v = self.b.ins().ushr_imm(src, lsb_src as i64);
            let v = self.b.ins().ishl_imm(v, lsb_dst as i64);
            let v = self.b.ins().band_imm(v, m);
            let d = self.rv(sf, rd);
            let d = self.b.ins().band_imm(d, !m);
            self.b.ins().bor(d, v)
        } else {
            let signed = op == 0;
            if s >= r {
                let width = s - r + 1;
                if signed {
                    let v = self.b.ins().ishl_imm(src, (ds - 1 - s) as i64);
                    self.b.ins().sshr_imm(v, (ds - width) as i64)
                } else {
                    let v = self.b.ins().ushr_imm(src, r as i64);
                    let m = mask(width);
                    let m = if sf { m as i64 } else { m as u32 as i32 as i64 };
                    self.b.ins().band_imm(v, m)
                }
            } else {
                let width = s + 1;
                let pos = ds - r;
                if signed {
                    let v = self.b.ins().ishl_imm(src, (ds - width) as i64);
                    self.b.ins().sshr_imm(v, (r - s - 1) as i64)
                } else {
                    let m = mask(width);
                    let m = if sf { m as i64 } else { m as u32 as i32 as i64 };
                    let v = self.b.ins().band_imm(src, m);
                    self.b.ins().ishl_imm(v, pos as i64)
                }
            }
        };
        self.setr(sf, rd, res)
    }

    fn sysreg(id: u16) -> (u16, u16, u16, u16, u16) {
        let id = id as u32;
        (((id >> 14) & 1) as u16 + 2, ((id >> 11) & 7) as u16, ((id >> 7) & 15) as u16, ((id >> 3) & 15) as u16, (id & 7) as u16)
    }
    fn mrs(&mut self, pc: u64, word: u32, rt: u8, id: u16) -> R<()> {
        let v = match Self::sysreg(id) {
            (3, 3, 13, 0, 3) => self.rt("aot_tsd_base", &[]).unwrap(),
            (3, 3, 13, 0, 2) => self.cld(I64, OFF_TPIDR),
            (3, 3, 4, 4, 0) => self.fpenv("aot_fpcr_get", None).unwrap(),
            (3, 3, 4, 4, 1) => self.fpenv("aot_fpsr_get", None).unwrap(),
            (3, 3, 4, 2, 0) => {
                let mut acc = self.iconst(I64, 0);
                for k in 0..4 {
                    let f = self.flag(k);
                    let f = self.b.ins().uextend(I64, f);
                    let f = self.b.ins().ishl_imm(f, 31 - k as i64);
                    acc = self.b.ins().bor(acc, f);
                }
                acc
            }
            (3, 3, 14, 0, 1) | (3, 3, 14, 0, 2) | (3, 3, 14, 0, 6) | (3, 3, 14, 0, 5) => self.rt("aot_cntvct", &[]).unwrap(),
            (3, 3, 14, 0, 0) => self.rt("aot_cntfrq", &[]).unwrap(),
            (3, 3, 0, 0, 7) => self.iconst(I64, 4),
            (3, 0, 0, 0, 5) => self.iconst(I64, 0),
            (3, 0, 0, 0, 0) => self.iconst(I64, 0x610f0000),
            _ => {
                self.unsup_call(pc, word, "mrs");
                return Ok(());
            }
        };
        self.setx(rt, v);
        Ok(())
    }
    /// Reading or writing FPCR and FPSR. Cranelift computes a value where it is first used and only once, so without the
    /// registers written before and read again after, an addition could get the rounding mode set after it, or raise its
    /// flags after they were read.
    fn fpenv(&mut self, f: &'static str, v: Option<Value>) -> Option<Value> {
        self.fsave();
        self.sync();
        let args: Vec<Value> = std::iter::once(self.c).chain(v).collect();
        let r = self.rt(f, &args);
        self.reload();
        r
    }
    fn msr(&mut self, pc: u64, word: u32, rt: u8, id: u16) -> R<()> {
        let v = self.x(rt);
        match Self::sysreg(id) {
            (3, 3, 13, 0, 2) => {
                self.cst(v, OFF_TPIDR);
            }
            (3, 3, 4, 4, 0) => {
                self.fpenv("aot_fpcr_set", Some(v));
            }
            (3, 3, 4, 4, 1) => {
                self.fpenv("aot_fpsr_set", Some(v));
            }
            (3, 3, 4, 2, 0) => {
                let mut f = [v; 4];
                for k in 0..4 {
                    let s = self.b.ins().ushr_imm(v, 31 - k as i64);
                    let s = self.b.ins().band_imm(s, 1);
                    f[k] = self.b.ins().ireduce(I8, s);
                }
                self.set_flags(f);
                self.lazy = None;
            }
            _ => self.unsup_call(pc, word, "msr"),
        }
        Ok(())
    }
}

/// the variant name of an instruction, for the fallback statistics
fn kind_name(ins: &Insn) -> String {
    let s = format!("{ins:?}");
    s.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("?").to_string()
}

// ---- bridges (what bridge.rs writes into vbridges.c), as Cranelift functions

/// A helper for building one bridge: c (the cpu_t pointer) and calls into the runtime and through the glue's slots.
struct Br<'b> {
    b: FunctionBuilder<'b>,
    c: Value,
    module: &'b mut ObjectModule,
}

impl Br<'_> {
    fn func(&mut self, name: &str, params: &[Type], ret: Option<Type>) -> FuncRef {
        let id = self.module.declare_function(name, Linkage::Import, &sysv_sig(params, ret)).unwrap();
        let n = self.b.func.declare_imported_user_function(UserExternalName::new(0, id.as_u32()));
        let sig = self.b.import_signature(sysv_sig(params, ret));
        self.b.import_function(ExtFuncData { name: ExternalName::user(n), signature: sig, colocated: true, patchable: false })
    }
    fn call(&mut self, name: &str, params: &[Type], ret: Option<Type>, args: &[Value]) -> Option<Value> {
        let f = self.func(name, params, ret);
        let call = self.b.ins().call(f, args);
        self.b.inst_results(call).first().copied()
    }
    /// the address of a data symbol of the glue
    fn data(&mut self, name: &str) -> Value {
        let id = self.module.declare_data(name, Linkage::Import, false, false).unwrap();
        let n = self.b.func.declare_imported_user_function(UserExternalName::new(1, id.as_u32()));
        let gv = self.b.create_global_value(GlobalValueData::Symbol { name: ExternalName::user(n), offset: 0.into(), colocated: true, tls: false });
        self.b.ins().symbol_value(I64, gv)
    }
    /// the address stored in a glue slot (an import's, bound at load time)
    fn slot(&mut self, name: &str) -> Value {
        let a = self.data(name);
        self.b.ins().load(I64, MemFlagsData::trusted(), a, 0)
    }
    fn x(&mut self, k: usize) -> Value {
        self.b.ins().load(I64, MemFlagsData::trusted(), self.c, (k * 8) as i32)
    }
    fn setx(&mut self, k: usize, v: Value) {
        self.b.ins().store(MemFlagsData::trusted(), v, self.c, (k * 8) as i32);
    }
    fn k32(&mut self, v: i64) -> Value {
        self.b.ins().iconst(I32, v)
    }
    fn generic(&mut self, t: Value) {
        self.call("aot_call_generic", &[I64, I64], None, &[self.c, t]);
    }
    /// x86's va_list {gp_offset = 48, fp_offset = 304 (both exhausted), overflow area, reg save area = 0} on this frame
    fn va(&mut self, overflow: Value) -> Value {
        let ss = self.b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 24, 3));
        let a = self.b.ins().stack_addr(I64, ss, 0);
        let (gp, fp, z) = (self.k32(48), self.k32(304), self.b.ins().iconst(I64, 0));
        self.b.ins().store(MemFlagsData::trusted(), gp, a, 0);
        self.b.ins().store(MemFlagsData::trusted(), fp, a, 4);
        self.b.ins().store(MemFlagsData::trusted(), overflow, a, 8);
        self.b.ins().store(MemFlagsData::trusted(), z, a, 16);
        a
    }
    /// x86 takes a by-value result's address as the first argument; arm in x8
    fn sret_shift(&mut self) {
        for k in (1..8).rev() {
            let v = self.x(k - 1);
            self.setx(k, v);
        }
        let v = self.x(8);
        self.setx(0, v);
    }
    /// bridge.rs string_conv, before the call: for an x86 callee (`x86` != 0) each std::string argument becomes an
    /// x86_64-layout copy in a frame slot of aot_xstr {w[3], arm} records (arm = 0: nothing to give back)
    fn string_pre(&mut self, sig: &crate::itanium::StrSig, x86: Value) -> Value {
        let n = sig.args.len().max(1);
        let ss = self.b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, 32 * n as u32, 3));
        let xs = self.b.ins().stack_addr(I64, ss, 0);
        let z = self.b.ins().iconst(I64, 0);
        for k in 0..n {
            self.b.ins().store(MemFlagsData::trusted(), z, xs, (32 * k + 24) as i32);
        }
        let args = sig.args.clone();
        let first = (sig.maybe_static && !args.is_empty()).then(|| args[0].0);
        self.if_then(x86, &mut |b| {
            // a static member has every argument one register lower
            let st = match first {
                Some(r) => {
                    let r = b.k32(r as i64);
                    b.call("aot_xstr_static", &[I64, I32], Some(I32), &[b.c, r]).unwrap()
                }
                None => b.k32(0),
            };
            for (k, &(reg, _)) in args.iter().enumerate() {
                let r = b.k32(reg as i64);
                let r = b.b.ins().isub(r, st);
                let s = b.b.ins().iadd_imm(xs, (32 * k) as i64);
                b.call("aot_xstr_in", &[I64, I32, I64], None, &[b.c, r, s]);
            }
        });
        xs
    }
    /// after the call: changed or taken strings go back, a returned `const std::string &` becomes an alternate view
    fn string_post(&mut self, sig: &crate::itanium::StrSig, x86: Value, xs: Value) {
        for (k, &(_, how)) in sig.args.iter().enumerate() {
            let s = self.b.ins().iadd_imm(xs, (32 * k) as i64);
            let back = self.k32((how != crate::itanium::StrArg::ConstRef) as i64);
            self.call("aot_xstr_out", &[I64, I32], None, &[s, back]);
        }
        if sig.ret_ref {
            let exc = self.b.ins().load(I64, MemFlagsData::trusted(), self.c, -8);
            let none = self.b.ins().icmp_imm(IntCC::Equal, exc, 0);
            let go = self.b.ins().band(none, x86);
            self.if_then(go, &mut |b| {
                let r = b.x(0);
                let v = b.call("aot_xstr_ret", &[I64], Some(I64), &[r]).unwrap();
                b.setx(0, v);
            });
        }
    }
    fn if_then(&mut self, cond: Value, body: &mut dyn FnMut(&mut Self)) {
        let (then, next) = (self.b.create_block(), self.b.create_block());
        self.b.ins().brif(cond, then, &[], next, &[]);
        self.b.switch_to_block(then);
        body(self);
        self.b.ins().jump(next, &[]);
        self.b.switch_to_block(next);
    }
}

/// Define a SysV function `name` with params/ret, whose body `f` builds.
fn define_fn(
    module: &mut ObjectModule,
    ctx: &mut cranelift_codegen::Context,
    fbc: &mut FunctionBuilderContext,
    isa: &OwnedTargetIsa,
    name: &str,
    params: &[Type],
    ret: Option<Type>,
    f: &mut dyn FnMut(&mut Br, &[Value]),
) -> Result<(), String> {
    let sig = sysv_sig(params, ret);
    let id = module.declare_function(name, Linkage::Export, &sig).map_err(|e| e.to_string())?;
    ctx.clear();
    ctx.func = ir::Function::with_name_signature(UserFuncName::user(0, id.as_u32()), sig);
    {
        let mut b = FunctionBuilder::new(&mut ctx.func, fbc);
        let entry = b.create_block();
        b.append_block_params_for_function_params(entry);
        b.switch_to_block(entry);
        let ps: Vec<Value> = b.block_params(entry).to_vec();
        let mut br = Br { c: ps[0], b, module };
        f(&mut br, &ps);
        if ret.is_none() {
            br.b.ins().return_(&[]);
        }
        br.b.seal_all_blocks();
        br.b.finalize(isa.frontend_config());
    }
    module.define_function(id, ctx).map_err(|e| format!("{name}: {e:?}"))?;
    Ok(())
}

/// The bridges of `imps` (lifted code calls them), the hinted ones, and aot_regarg_call over every import name, as one
/// object; fills in what the glue object must provide for them (slots, strings, caches, generic asm bridges).
pub fn bridges(
    imps: &[(usize, String)],
    hinted: &[(usize, String, crate::bridge::Extra)],
    all_names: &[&str],
    g: &mut crate::glue::In,
) -> Result<Vec<u8>, String> {
    use crate::bridge::{classify, Kind};
    use crate::glue as gl;
    let isa = isa(TARGET)?;
    let builder = ObjectBuilder::new(isa.clone(), "m27aot-bridges", cranelift_module::default_libcall_names()).map_err(|e| e.to_string())?;
    let mut module = ObjectModule::new(builder);
    let mut ctx = cranelift_codegen::Context::new();
    let mut fbc = FunctionBuilderContext::new();
    let mut targets: BTreeSet<(usize, String)> = BTreeSet::new();
    let c1 = [I64];
    for (i, name) in imps {
        let i = *i;
        let x = crate::x86names::x86_name(name);
        let bname = format!("B_{i}");
        let ts = gl::target_slot(i);
        let kind = classify(name);
        if std::env::var_os("M27AOT_CL_BRIDGE_LOG").is_some() {
            eprintln!("m27aot-bridge: B_{i} {name} {}", format!("{kind:?}").split(['(', ' ', '{']).next().unwrap_or(""));
        }
        if !matches!(kind, Kind::Generic | Kind::Chkstk | Kind::Tlv | Kind::Fenv(_) | Kind::RegArg(_) | Kind::VaList(..) | Kind::VaFmtVia(..) | Kind::SetJmp(_) | Kind::LongJmp(_)) {
            targets.insert((i, x.clone()));
        }
        let mut body: Box<dyn FnMut(&mut Br, &[Value])> = match kind {
            Kind::Generic => {
                g.generic.push((i, x.clone()));
                continue;
            }
            Kind::SetJmp(how) => {
                g.setjmp.push((i, how));
                continue;
            }
            Kind::LongJmp(how) => Box::new(move |b, _| {
                let h = b.k32(how as i64);
                b.call("aot_longjmp", &[I64, I32], None, &[b.c, h]);
            }),
            Kind::Fatal => {
                g.fatal.push((i, x.clone()));
                let n = gl::fatal_name(i);
                Box::new(move |b, _| {
                    let s = b.data(&n);
                    b.call("aot_fatal_call", &[I64, I64], None, &[b.c, s]);
                    let t = b.slot(&ts);
                    b.generic(t);
                })
            }
            Kind::Chkstk => Box::new(|b, _| {
                b.call("aot_chkstk", &[I64], None, &[b.c]);
            }),
            Kind::SretCallbacks => Box::new(move |b, _| {
                b.call("aot_sret_callbacks", &[I64], None, &[b.c]);
                let t = b.slot(&ts);
                b.generic(t);
            }),
            Kind::Tlv => Box::new(|b, _| {
                b.call("aot_tlv", &[I64], None, &[b.c]);
            }),
            Kind::SslCipher(how) => Box::new(move |b, _| {
                let t = b.slot(&ts);
                let h = b.k32(how as i64);
                b.call("aot_ssl_cipher", &[I64, I64, I32], None, &[b.c, t, h]);
            }),
            Kind::Gss(args) => Box::new(move |b, _| {
                let t = b.slot(&ts);
                let a = b.b.ins().iconst(I64, args as i64);
                b.call("aot_gss", &[I64, I64, I64], None, &[b.c, t, a]);
            }),
            Kind::GssSet(how) => Box::new(move |b, _| {
                let t = b.slot(&ts);
                let h = b.k32(how as i64);
                b.call("aot_gss_set", &[I64, I64, I32], None, &[b.c, t, h]);
            }),
            Kind::Rt(f) => Box::new(move |b, _| {
                let t = b.slot(&ts);
                b.call(f, &[I64, I64], None, &[b.c, t]);
            }),
            Kind::Fenv(k) => Box::new(move |b, _| {
                let w = b.k32(k as i64);
                b.call("aot_fenv", &[I64, I32], None, &[b.c, w]);
            }),
            Kind::SwiftXi(how) => Box::new(move |b, _| {
                let t = b.slot(&ts);
                let a = b.k32(how as i64);
                b.call("aot_call_swiftxi", &[I64, I64, I32], None, &[b.c, t, a]);
            }),
            Kind::SwiftNext(how) => Box::new(move |b, _| {
                let t = b.slot(&ts);
                let a = b.k32(how as i64);
                b.call("aot_call_next", &[I64, I64, I32], None, &[b.c, t, a]);
            }),
            Kind::RegArg(r) => {
                g.valist.push((i, format!("_{}", r.func)));
                let f = gl::valist_fn(i);
                Box::new(move |b, _| {
                    let p = b.slot(&f);
                    let a = b.x(r.reg);
                    let mut sig = sysv_sig(&[I64], if r.ret { Some(I64) } else { None });
                    sig.call_conv = CallConv::SystemV;
                    let sr = b.b.import_signature(sig);
                    let call = b.b.ins().call_indirect(sr, p, &[a]);
                    if r.ret {
                        let v = b.b.inst_results(call)[0];
                        b.setx(0, v);
                    }
                })
            }
            Kind::MsgSend(send) => {
                g.stret.push((i, send.stret().to_string()));
                let ss = gl::stret_slot(i);
                Box::new(move |b, _| {
                    let t = b.slot(&ts);
                    let s = b.slot(&ss);
                    let k = b.k32(send as i64);
                    b.call("aot_msgsend", &[I64, I64, I64, I32], None, &[b.c, t, s, k]);
                })
            }
            Kind::TakesVaList(k) => Box::new(move |b, _| {
                let ov = b.x(k);
                let va = b.va(ov);
                b.setx(k, va);
                let t = b.slot(&ts);
                b.generic(t);
            }),
            Kind::PthreadStack(how) => Box::new(move |b, _| {
                let t = b.slot(&ts);
                let h = b.k32(how as i64);
                b.call("aot_pthread_stack", &[I64, I64, I32], None, &[b.c, t, h]);
            }),
            Kind::GetImp(how) => Box::new(move |b, _| {
                let t = b.slot(&ts);
                let h = b.k32(how as i64);
                b.call("aot_get_imp", &[I64, I64, I32], None, &[b.c, t, h]);
            }),
            Kind::Jit(how) => Box::new(move |b, _| {
                let t = b.slot(&ts);
                let h = b.k32(how as i64);
                b.call("aot_jit_call", &[I64, I64, I32], None, &[b.c, t, h]);
            }),
            Kind::VaListFmt(k, flavor) => Box::new(move |b, _| {
                let t = b.slot(&ts);
                let (kk, fl) = (b.k32(k as i64), b.k32(flavor as i64));
                b.call("aot_call_valist", &[I64, I64, I32, I32], None, &[b.c, t, kk, fl]);
            }),
            Kind::Midi(how) => Box::new(move |b, _| {
                let t = b.slot(&ts);
                let h = b.k32(how as i64);
                b.call("aot_midi", &[I64, I64, I32], None, &[b.c, t, h]);
            }),
            Kind::RetExt(e) => Box::new(move |b, _| {
                let t = b.slot(&ts);
                b.generic(t);
                let x0 = b.x(0);
                let v = match e {
                    'c' | 's' => {
                        let n = b.b.ins().ireduce(if e == 'c' { I8 } else { I16 }, x0);
                        let w = b.b.ins().sextend(I32, n);
                        b.b.ins().uextend(I64, w)
                    }
                    'S' => {
                        let n = b.b.ins().ireduce(I16, x0);
                        b.b.ins().uextend(I64, n)
                    }
                    _ => {
                        let n = b.b.ins().ireduce(I8, x0);
                        b.b.ins().uextend(I64, n)
                    }
                };
                b.setx(0, v);
            }),
            Kind::SwiftPk(pk) => {
                g.swiftpk.push((i, pk));
                let p = gl::swift_pk(i);
                let n = pk.len() as i64;
                Box::new(move |b, _| {
                    let t = b.slot(&ts);
                    let a = b.data(&p);
                    let k = b.k32(n);
                    b.call("aot_call_swiftpk", &[I64, I64, I64, I32], None, &[b.c, t, a, k]);
                })
            }
            Kind::SretX8 => Box::new(move |b, _| {
                b.sret_shift();
                let t = b.slot(&ts);
                b.generic(t);
            }),
            Kind::CxxStr(sig, this) => Box::new(move |b, _| {
                let me = b.x(0);
                let t = b.slot(&ts);
                let entry = b.call("aot_is_entry", &[I64], Some(I32), &[t]).unwrap();
                let x86 = b.b.ins().icmp_imm(IntCC::Equal, entry, 0);
                let xs = b.string_pre(&sig, x86);
                b.generic(t);
                b.string_post(&sig, x86, xs);
                if this {
                    let exc = b.b.ins().load(I64, MemFlagsData::trusted(), b.c, -8);
                    let none = b.b.ins().icmp_imm(IntCC::Equal, exc, 0);
                    b.if_then(none, &mut |b| b.setx(0, me));
                }
            }),
            Kind::ReturnsThis => Box::new(move |b, _| {
                let me = b.x(0);
                let t = b.slot(&ts);
                b.generic(t);
                let exc = b.b.ins().load(I64, MemFlagsData::trusted(), b.c, -8);
                let none = b.b.ins().icmp_imm(IntCC::Equal, exc, 0);
                b.if_then(none, &mut |b| b.setx(0, me));
            }),
            Kind::VaFmt(n, f, flavor) => Box::new(move |b, _| {
                let t = b.slot(&ts);
                let (a, f2, fl) = (b.k32(n as i64), b.k32(f as i64), b.k32(flavor as i64));
                b.call("aot_call_fmt", &[I64, I64, I32, I32, I32], None, &[b.c, t, a, f2, fl]);
            }),
            Kind::VaPairs(n, dbl) => Box::new(move |b, _| {
                let t = b.slot(&ts);
                let (a, d) = (b.k32(n as i64), b.k32(dbl as i64));
                b.call("aot_call_pairs", &[I64, I64, I32, I32], None, &[b.c, t, a, d]);
            }),
            Kind::VaFmtVia(n, v, flavor) => {
                g.valist.push((i, format!("_{v}")));
                let f = gl::valist_fn(i);
                Box::new(move |b, _| {
                    let p = b.slot(&f);
                    let (nn, fl) = (b.k32(n as i64), b.k32(flavor as i64));
                    b.call("aot_call_vafmt", &[I64, I64, I32, I32], None, &[b.c, p, nn, fl]);
                })
            }
            Kind::VaList(n, v) => {
                g.valist.push((i, format!("_{v}")));
                let f = gl::valist_fn(i);
                Box::new(move |b, _| {
                    let p = b.slot(&f);
                    let sp = b.b.ins().load(I64, MemFlagsData::trusted(), b.c, 248);
                    let va = b.va(sp);
                    let mut args: Vec<Value> = (0..n).map(|k| b.x(k)).collect();
                    args.push(va);
                    let ps = vec![I64; n + 1];
                    let sr = b.b.import_signature(sysv_sig(&ps, Some(I64)));
                    let call = b.b.ins().call_indirect(sr, p, &args);
                    let r = b.b.inst_results(call)[0];
                    b.setx(0, r);
                })
            }
            Kind::Csig(enc) => {
                g.csig.push((i, enc));
                let cs = gl::csig_cache(i);
                Box::new(move |b, _| {
                    let t = b.slot(&ts);
                    let a = b.data(&cs);
                    b.call("aot_call_csig", &[I64, I64, I64], None, &[b.c, t, a]);
                })
            }
            Kind::CsigVa(enc, n) => {
                g.csig.push((i, enc));
                let cs = gl::csig_cache(i);
                Box::new(move |b, _| {
                    let t = b.slot(&ts);
                    let a = b.data(&cs);
                    let k = b.k32(n as i64);
                    b.call("aot_call_csig_va", &[I64, I64, I64, I32], None, &[b.c, t, a, k]);
                })
            }
            Kind::VaInt(n) => Box::new(move |b, _| {
                let t = b.slot(&ts);
                let k = b.k32(n as i64);
                b.call("aot_call_vaint", &[I64, I64, I32], None, &[b.c, t, k]);
            }),
        };
        define_fn(&mut module, &mut ctx, &mut fbc, &isa, &bname, &c1, None, &mut *body)?;
    }
    // hinted: a va_list argument and/or a result in memory, for x86 callees only (bridge.rs emit_hinted)
    for (i, name, x) in hinted {
        let i = *i;
        targets.insert((i, crate::x86names::x86_name(name)));
        let ts = gl::target_slot(i);
        let this = crate::itanium::returns_this(name);
        let strs = crate::bridge::string_sig(name);
        let x = *x;
        define_fn(&mut module, &mut ctx, &mut fbc, &isa, &x.bridge(i), &c1, None, &mut |b, _| {
            let t = b.slot(&ts);
            let entry = b.call("aot_is_entry", &[I64], Some(I32), &[t]).unwrap();
            let x86 = b.b.ins().icmp_imm(IntCC::Equal, entry, 0);
            if let Some(k) = x.va_list {
                let k = k as usize;
                let ov = b.x(k);
                let va = b.va(ov);
                b.if_then(x86, &mut |b| b.setx(k, va));
            }
            let me = b.x(0);
            // string arguments are converted in their arm registers, before the result address moves into x0
            let xs = strs.as_ref().map(|s| b.string_pre(s, x86));
            if x.sret {
                b.if_then(x86, &mut |b| b.sret_shift());
            }
            b.generic(t);
            if let (Some(s), Some(xs)) = (&strs, xs) {
                b.string_post(s, x86, xs);
            }
            if this {
                let exc = b.b.ins().load(I64, MemFlagsData::trusted(), b.c, -8);
                let none = b.b.ins().icmp_imm(IntCC::Equal, exc, 0);
                b.if_then(none, &mut |b| b.setx(0, me));
            }
        })?;
    }
    // aot_regarg_call(c, target): the register-argument entry points among all imports
    let found: std::collections::BTreeMap<&str, crate::bridge::RegArg> =
        all_names.iter().filter_map(|&n| crate::bridge::reg_arg(n).map(|r| (n, r))).collect();
    let found: Vec<(String, crate::bridge::RegArg)> = found.into_iter().map(|(n, r)| (n.to_string(), r)).collect();
    for (n, r) in &found {
        g.regarg.push((n.clone(), format!("_{}", r.func)));
    }
    define_fn(&mut module, &mut ctx, &mut fbc, &isa, "aot_regarg_call", &[I64, I64], Some(I32), &mut |b, ps| {
        let target = ps[1];
        for (k, (_, r)) in found.iter().enumerate() {
            let a = b.slot(&gl::regarg_name(k));
            let hit = b.b.ins().icmp(IntCC::Equal, target, a);
            let (then, next) = (b.b.create_block(), b.b.create_block());
            b.b.ins().brif(hit, then, &[], next, &[]);
            b.b.switch_to_block(then);
            let p = b.slot(&gl::regarg_fn(k));
            let arg = b.x(r.reg);
            let sr = b.b.import_signature(sysv_sig(&[I64], if r.ret { Some(I64) } else { None }));
            let call = b.b.ins().call_indirect(sr, p, &[arg]);
            if r.ret {
                let v = b.b.inst_results(call)[0];
                b.setx(0, v);
            }
            let one = b.k32(1);
            b.b.ins().return_(&[one]);
            b.b.switch_to_block(next);
        }
        let z = b.k32(0);
        b.b.ins().return_(&[z]);
    })?;
    g.targets.extend(targets);
    module.finish().emit().map_err(|e| e.to_string())
}

#[cfg(test)]
mod string_bridge_tests {
    /// The bridge object for `imps` (and `hinted`), as bytes: its symbol table names what the bridges call.
    fn object(imps: &[(usize, String)], hinted: &[(usize, String, crate::bridge::Extra)]) -> Vec<u8> {
        let mut g = crate::glue::In {
            parts: 7,
            base: 0x1_0000_0000,
            entries: vec![],
            noroom: vec![],
            code_lo: 0,
            code_hi: 0,
            name: "t",
            eh_sect: [0; 4],
            tlv_sect: [0; 2],
            swdoors: vec![],
            variadic_sel: vec![],
            targets: vec![],
            generic: vec![],
            setjmp: vec![],
            stret: vec![],
            fatal: vec![],
            csig: vec![],
            swiftpk: vec![],
            valist: vec![],
            regarg: vec![],
            icsig: vec![],
        };
        super::bridges(imps, hinted, &[], &mut g).unwrap()
    }
    fn has(o: &[u8], s: &str) -> bool {
        o.windows(s.len() + 1).any(|w| &w[..s.len()] == s.as_bytes() && w[s.len()] == 0)
    }

    /// The Cranelift bridges convert std::string arguments as the C ones do (bridge.rs string_conv)
    #[test]
    fn string_arguments_and_results() {
        crate::bridge::note_imports(["__ZN8SaClientD1Ev"]);
        let set = "__ZN8SaClient10setHandlerERKNSt3__112basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEEi".to_string();
        let ctor = "__ZN8SaClientC1ENSt3__112basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEE".to_string();
        let name = "__ZNK19CLConnectionMessage4nameEv".to_string();
        let o = object(&[(0, set.clone()), (1, ctor), (2, name)], &[]);
        for f in ["_aot_is_entry", "_aot_xstr_static", "_aot_xstr_in", "_aot_xstr_out", "_aot_xstr_ret", "_B_0", "_B_1", "_B_2"] {
            assert!(has(&o, f), "{f}");
        }
        // a call site with a result address converts too
        let o = object(&[], &[(0, set, crate::bridge::Extra { sret: true, va_list: None })]);
        assert!(has(&o, "_aot_xstr_in") && has(&o, "_aot_xstr_out") && has(&o, "_B_0s"));
        // nothing of it for a constructor without strings
        let o = object(&[(0, "__ZNSt3__16localeC1Ev".into())], &[]);
        assert!(!has(&o, "_aot_xstr_in") && has(&o, "_B_0"));
    }
}
