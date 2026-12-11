use std::ops::Index;

use pcg::borrow_pcg::FunctionData;
use prusti_interface::environment::body::MirBody;
use prusti_rustc_interface::{
    index::IndexVec,
    middle::{mir, ty},
    span::def_id::DefId,
};

use task_encoder::{EncodeFullResult, TaskEncoder, TaskEncoderDependencies};
use vir::HasType;

use crate::encoders::{
    TyUseImpureEnc,
    ty::{RustTyDecomposition, use_impure::TyUseImpure},
};

pub struct MirLocalDefEnc;

#[derive(Clone, Debug)]
pub struct MirLocalDefEncOutputRef {
    pub arg_count: usize,
}
impl task_encoder::OutputRefAny for MirLocalDefEncOutputRef {}

#[derive(Clone, Copy)]
pub struct MirLocalDefEncOutput<'vir> {
    /// The definitions of the locals; `None` for the locals only serving
    /// specification-only arms, which are invisible in the encoding.
    locals: &'vir IndexVec<mir::Local, Option<LocalDef<'vir>>>,
    pub arg_count: usize,
}

impl<'vir> MirLocalDefEncOutput<'vir> {
    /// Returns the definition of the given local, or `None` if the local
    /// only serves specification-only arms.
    pub fn get(&self, local: mir::Local) -> Option<LocalDef<'vir>> {
        self.locals[local]
    }

    /// Returns the definitions for the function return value.
    pub fn ret(&self) -> LocalDef<'vir> {
        self[mir::RETURN_PLACE]
    }

    /// The snapshot type of the fn return value. Used to construct e.g. the
    /// `FunctionIdn`.
    pub fn snap_ty_return(&self) -> vir::TypeSnap<'vir> {
        self.ret().local_snap.ty()
    }

    fn arg_locals(&self) -> impl Iterator<Item = mir::Local> + '_ {
        (1..=self.arg_count).map(mir::Local::from)
    }

    /// Creates an iterator of all fn arguments. Can be used to construct e.g.
    /// type assertions.
    pub fn args(&self) -> impl Iterator<Item = LocalDef<'vir>> + '_ {
        self.arg_locals().map(|local| self[local])
    }

    /// Creates an iterator of the snapshot type of all fn arguments. Used to
    /// construct e.g. the `FunctionIdn`.
    pub fn snap_ty_args(&self) -> impl Iterator<Item = vir::TypeSnap<'vir>> + '_ {
        self.args().map(|arg| arg.local_snap.ty())
    }

    /// Creates an iterator of the snapshot type of all fn arguments. Used to
    /// construct e.g. the `FunctionIdn`.
    pub fn local_decl_args(&self) -> impl Iterator<Item = vir::LocalDeclSnap<'vir>> + '_ {
        self.args().map(|arg| arg.local_snap)
    }

    pub fn local_decl_ret(&self) -> vir::LocalDeclSnap<'vir> {
        self.ret().local_snap
    }

    /// The variables of the arguments' snapshots in a later state (after the
    /// call, or once a borrow of the result expires), for specifications
    /// over two states (see `SpecArgs::two_state`).
    pub fn local_decl_args_later(&self) -> impl Iterator<Item = vir::LocalDeclSnap<'vir>> + '_ {
        self.args().map(|arg| arg.local_snap_later)
    }

    /// The variables a specification over two states is reified with (see
    /// `SpecArgs::two_state`), where the inputs among `shallow_inputs` (as
    /// locals of the specification, whose result follows the arguments) are
    /// of their shallow snapshot.
    pub fn spec_vars(
        &self,
        vcx: &'vir vir::VirCtxt<'vir>,
        shallow_inputs: &[mir::Local],
    ) -> SpecVars<'vir> {
        let var = |spec_local: mir::Local, decl: vir::LocalDeclSnap<'vir>, shallow_ty| {
            if shallow_inputs.contains(&spec_local) {
                vcx.mk_local_decl(decl.name, shallow_ty)
            } else {
                decl
            }
        };
        let args = |later: bool| {
            self.arg_locals()
                .map(|local| {
                    let def = self[local];
                    let decl = if later {
                        def.local_snap_later
                    } else {
                        def.local_snap
                    };
                    var(local, decl, def.shallow_snap_ty)
                })
                .collect()
        };
        let ret = self.ret();
        SpecVars {
            args: args(false),
            args_later: args(true),
            ret: var(
                mir::Local::from_usize(self.arg_count + 1),
                ret.local_snap,
                ret.shallow_snap_ty,
            ),
        }
    }
}

/// The variables a specification over two states is reified with (see
/// `MirLocalDefEncOutput::spec_vars`).
pub struct SpecVars<'vir> {
    /// The arguments' snapshots before the call.
    pub args: Vec<vir::LocalDeclSnap<'vir>>,
    /// The arguments' snapshots in the later state.
    pub args_later: Vec<vir::LocalDeclSnap<'vir>>,
    /// The result's snapshot.
    pub ret: vir::LocalDeclSnap<'vir>,
}

pub type MirLocalDefEncError = ();

#[derive(Clone, Copy)]
pub struct LocalDef<'vir> {
    pub local: vir::LocalDeclRef<'vir>,
    pub local_snap: vir::LocalDeclSnap<'vir>,
    /// The variable of the snapshot in a later state (see
    /// `MirLocalDefEncOutput::local_decl_args_later`).
    pub local_snap_later: vir::LocalDeclSnap<'vir>,
    pub local_ex: vir::ExprRef<'vir>,
    pub impure_snap: vir::ExprSnap<'vir>,
    /// The shallow snapshot, which (unlike `impure_snap`) needs no permission
    /// to what the local's mutable references point to. Use it to locate
    /// these referents.
    pub impure_shallow_snap: vir::ExprSnap<'vir>,
    pub impure_pred: vir::ExprBool<'vir>,
    /// The type of the local's shallow snapshot (that of `local_snap` if the
    /// type has no deep snapshot).
    pub shallow_snap_ty: vir::TypeSnap<'vir>,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum MirLocalDefEncTask<'vir> {
    // TODO: is this case needed?
    #[allow(dead_code)]
    ExternSpec(DefId),
    Local {
        def_id: DefId,
        all_locals: bool,
    },
    LocalSubsts {
        def_id: DefId,
        context_def_id: DefId,
        substs: ty::GenericArgsRef<'vir>,
        all_locals: bool,
    },
}

impl<'vir> MirLocalDefEncTask<'vir> {
    fn all_locals(self) -> bool {
        match self {
            MirLocalDefEncTask::ExternSpec(_) => true,
            MirLocalDefEncTask::Local { all_locals, .. } => all_locals,
            MirLocalDefEncTask::LocalSubsts { all_locals, .. } => all_locals,
        }
    }

    fn substs(self, vcx: &vir::VirCtxt<'vir>) -> ty::GenericArgsRef<'vir> {
        match self {
            MirLocalDefEncTask::ExternSpec(def_id) | MirLocalDefEncTask::Local { def_id, .. } => {
                ty::GenericArgs::identity_for_item(vcx.tcx(), def_id)
            }
            MirLocalDefEncTask::LocalSubsts { substs, .. } => substs,
        }
    }

    /// The body whose locals are encoded, or `None` if there is none to
    /// encode, in which case the locals are derived from the signature
    /// instead.
    ///
    /// The body is never instantiated: the encoding is generic, and the
    /// callers that do pass substs only need them for the signature.
    fn body(self) -> Option<MirBody<'vir>> {
        match self {
            MirLocalDefEncTask::ExternSpec(def_id) => Some(crate::encoders::spec_body(def_id)),
            MirLocalDefEncTask::Local { def_id, .. }
            | MirLocalDefEncTask::LocalSubsts { def_id, .. } => {
                crate::encoders::impure_body(def_id)
            }
        }
    }

    fn def_id(self) -> DefId {
        match self {
            MirLocalDefEncTask::ExternSpec(def_id) => def_id,
            MirLocalDefEncTask::Local { def_id, .. } => def_id,
            MirLocalDefEncTask::LocalSubsts { def_id, .. } => def_id,
        }
    }

    fn context_def_id(self) -> DefId {
        match self {
            MirLocalDefEncTask::ExternSpec(def_id) => def_id,
            MirLocalDefEncTask::Local { def_id, .. } => def_id,
            MirLocalDefEncTask::LocalSubsts { context_def_id, .. } => context_def_id,
        }
    }
}

impl TaskEncoder for MirLocalDefEnc {
    task_encoder::encoder_cache!(MirLocalDefEnc);
    const ENCODER_NAME: &'static str = "MIR local def encoder";

    type TaskDescription<'vir> = MirLocalDefEncTask<'vir>;

    type OutputRef<'vir> = MirLocalDefEncOutputRef;
    type OutputFullDependency<'vir> = MirLocalDefEncOutput<'vir>;

    type EncodingError = MirLocalDefEncError;

    fn task_to_key<'vir>(task: &Self::TaskDescription<'vir>) -> Self::TaskKey<'vir> {
        *task
    }

    fn do_encode_full<'vir>(
        task_key: &Self::TaskKey<'vir>,
        deps: &mut TaskEncoderDependencies<'vir, Self>,
    ) -> EncodeFullResult<'vir, Self> {
        fn mk_local_def<'vir>(
            vcx: &'vir vir::VirCtxt<'vir>,
            local: mir::Local,
            ty: TyUseImpure<'vir>,
        ) -> LocalDef<'vir> {
            let ref_local = vir::vir_format!(vcx, "_{}p", local.index());
            let snap_local = vir::vir_format!(vcx, "_{}s", local.index());
            let local = vcx.mk_local_decl(ref_local, vir::TYPE_REF);
            let local_snap = vcx.mk_local_decl(snap_local, ty.snapshot());
            let snap_later_local = vir::vir_format!(vcx, "{snap_local}_later");
            let local_snap_later = vcx.mk_local_decl(snap_later_local, ty.snapshot());
            let local_ex = vcx.mk_local_ex(local);
            let impure_snap = ty.ref_to_deep_snap(local_ex);
            let impure_shallow_snap = ty.ref_to_shallow_snap(local_ex);
            let impure_pred = ty.ref_to_pred(vcx, local_ex, None);
            LocalDef {
                local,
                local_snap,
                local_snap_later,
                local_ex,
                impure_snap,
                impure_shallow_snap,
                impure_pred,
                shallow_snap_ty: ty.shallow_snapshot(),
            }
        }

        vir::with_vcx(|vcx| {
            // TODO: refactor this a bit: split into one encoder for arguments (only)
            //   and one for locals (only)
            let data = if let Some(body) = task_key.body() {
                deps.emit_output_ref(
                    *task_key,
                    MirLocalDefEncOutputRef {
                        arg_count: body.arg_count,
                    },
                )?;
                // Locals only serving specification-only arms are never
                // used in the encoding; give them no definition so that
                // their types are not encoded. Arguments and the return
                // place never serve only a spec arm, so args-only tasks skip
                // the analysis.
                let spec_only_locals = if task_key.all_locals() {
                    deps.require_dep::<crate::encoders::mir_fn::SpecBlocksEnc>(task_key.def_id())?
                        .spec_arms
                        .spec_only_locals
                } else {
                    Default::default()
                };
                let locals = IndexVec::from_fn_n(
                    |local: mir::Local| {
                        if spec_only_locals.contains(&local) {
                            return None;
                        }
                        let rust_ty = body.local_decls[local].ty;
                        let rust_ty_task = RustTyDecomposition::from_ty(rust_ty, task_key.def_id());
                        let ty = deps.require_dep::<TyUseImpureEnc>(rust_ty_task).unwrap();
                        Some(mk_local_def(vcx, local, ty))
                    },
                    if task_key.all_locals() {
                        body.local_decls.len()
                    } else {
                        // return + arguments
                        1 + body.arg_count
                    },
                );
                MirLocalDefEncOutput {
                    locals: vcx.alloc(locals),
                    arg_count: body.arg_count,
                }
            } else {
                let typing_env = ty::TypingEnv::post_analysis(vcx.tcx(), task_key.context_def_id());
                // `identity_fn_sig` rather than the `fn_sig` query, which
                // closures do not have: their body signature (the
                // environment followed by the untupled parameters) is read
                // off their type instead.
                let sig = FunctionData::new(task_key.def_id()).identity_fn_sig(vcx.tcx());
                let sig = vcx.tcx().instantiate_and_normalize_erasing_regions(
                    task_key.substs(vcx),
                    typing_env,
                    ty::EarlyBinder::bind(vcx.tcx(), sig),
                );
                deps.emit_output_ref(
                    *task_key,
                    MirLocalDefEncOutputRef {
                        arg_count: sig.inputs().len(),
                    },
                )?;

                let locals = (0..sig.inputs_and_output.len())
                    .map(mir::Local::from)
                    .map(|local: mir::Local| {
                        let rust_ty = if local == mir::RETURN_PLACE {
                            sig.output()
                        } else {
                            sig.inputs()[local.index() - 1]
                        };
                        let rust_ty_task =
                            RustTyDecomposition::from_ty(rust_ty, task_key.context_def_id());
                        let ty = deps.require_dep::<TyUseImpureEnc>(rust_ty_task)?;
                        Ok(Some(mk_local_def(vcx, local, ty)))
                    })
                    .collect::<Result<IndexVec<_, _>, _>>()?;

                MirLocalDefEncOutput {
                    locals: vcx.alloc(locals),
                    arg_count: sig.inputs().len(),
                }
            };
            Ok(((), data))
        })
    }
}

impl<'vir> Index<mir::Local> for MirLocalDefEncOutput<'vir> {
    type Output = LocalDef<'vir>;
    fn index(&self, index: mir::Local) -> &Self::Output {
        self.locals[index]
            .as_ref()
            .unwrap_or_else(|| panic!("spec-only local {index:?} has no definition"))
    }
}
