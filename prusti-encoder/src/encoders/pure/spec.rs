use std::borrow::Borrow;

use prusti_interface::{
    PrustiError,
    specs::{specifications::find_trait_method_substs, typed::Pledge},
};
use prusti_rustc_interface::{
    middle::{mir, ty},
    span::{Span, def_id::DefId},
};

use rustc_hash::FxHashMap;
use task_encoder::{EncodeFullError, EncodeFullResult, TaskEncoder, TaskEncoderDependencies};
use vir::{CastType, HasType};

use crate::encoders::{
    MirLocalDefEncTask, MirPureEnc,
    mir_pure::{MirPureEncOutput, PureKind, SpecState},
    ty::generics::{GArgs, GParams, identity_params},
};
pub struct MirSpecEnc;

/// The VIR expression and span corresponding to either the lhs or rhs of a
/// pledge. It will be conjoined to the permission expression of the
/// corresponding side of the wand for the encoded pledge.
#[derive(Debug, Clone, Copy)]
pub struct PledgeExpr<'vir> {
    expr: &'vir MirPureEncOutput<'vir>,
}

/// The values a specification (e.g. a pledge, or a postcondition over two
/// states) is reified with, by local, and the local standing for the result.
#[derive(Debug, Clone, Copy)]
pub struct SpecArgs<'vir>(&'vir FxHashMap<mir::Local, vir::ExprSnap<'vir>>, mir::Local);

impl<'vir> std::ops::Index<mir::Local> for SpecArgs<'vir> {
    type Output = vir::ExprSnap<'vir>;

    fn index(&self, index: mir::Local) -> &Self::Output {
        if index == mir::RETURN_PLACE {
            &self.0[&self.1]
        } else {
            &self.0[&index]
        }
    }
}

impl<'vir> SpecArgs<'vir> {
    /// Arguments for a specification over two states: outside of `old`, the
    /// arguments are `later`, their values after the call (or once a borrow
    /// of the result expires); inside of it, `pre`, their values before the
    /// call.
    pub fn two_state(
        result: vir::ExprSnap<'vir>,
        pre: &[vir::ExprSnap<'vir>],
        later: &[vir::ExprSnap<'vir>],
    ) -> Self {
        let SpecArgs(args, result_local) = PledgeExpr::pledge_args(result, later);
        let mut args = args.clone();
        for (idx, pre) in pre.iter().enumerate() {
            args.insert(pre_state_key(mir::Local::from_usize(idx + 1)), *pre);
        }
        vir::with_vcx(|vcx| SpecArgs(vcx.alloc(args), result_local))
    }
}

impl<'vir> PledgeExpr<'vir> {
    pub fn new(expr: &'vir MirPureEncOutput<'vir>) -> Self {
        Self { expr }
    }

    pub fn pledge_args<T: Borrow<vir::ExprSnap<'vir>>>(
        result: vir::ExprSnap<'vir>,
        args: impl IntoIterator<Item = T>,
    ) -> SpecArgs<'vir> {
        let mut all_args: FxHashMap<mir::Local, _> = args
            .into_iter()
            .enumerate()
            .map(|(idx, a)| ((idx + 1).into(), *a.borrow()))
            .collect();
        let result_local = (all_args.len() + 1).into();
        all_args.insert(result_local, result);
        vir::with_vcx(|vcx| SpecArgs(vcx.alloc(all_args), result_local))
    }

    pub fn expr(&self, args: SpecArgs<'vir>) -> vir::ExprBool<'vir> {
        self.expr.reify(args.0).downcast_ty()
    }

    pub fn expr_at_label(&self, args: SpecArgs<'vir>, label: &'vir str) -> vir::ExprBool<'vir> {
        self.expr
            .reify_at(args.0, vir::OldLabel::Label(label))
            .downcast_ty()
    }

    pub fn span(&self) -> Span {
        vir::with_vcx(|vcx| vcx.tcx().def_span(self.expr.def_id))
    }
}

/// The key under which the pre-state snapshot of argument `local` is passed
/// to a specification over two states, read inside `old` (see
/// `SpecArgs::two_state`). Without it, `old` reads the argument's
/// regular snapshot.
pub fn pre_state_key(local: mir::Local) -> mir::Local {
    // Far above any real local.
    mir::Local::from_usize((1 << 24) + local.as_usize())
}

/// VIR expressions for a pledge, including a user-written `assert_on_expiry`
/// predicate if present.
#[derive(Clone, Copy, Debug)]
pub struct EncodedPledge<'vir> {
    /// The VIR expression and span corresponding to the `assert_on_expiry`
    /// predicate, if present.
    pub expiry_obligation: Option<PledgeExpr<'vir>>,
    /// The pure rhs of the wand.
    pub expiry_postcondition: PledgeExpr<'vir>,
}

#[derive(Clone)]
pub struct MirSpecEncOutput<'vir> {
    /// Each precondition paired with the source span of its spec item.
    pub pres: Vec<(vir::ExprBool<'vir>, Span)>,
    /// Each postcondition paired with the source span of its spec item.
    pub posts: Vec<(vir::ExprBool<'vir>, Span)>,
    pub pledges: Vec<EncodedPledge<'vir>>,
    pub pre_args: &'vir FxHashMap<mir::Local, vir::ExprSnap<'vir>>,
    #[allow(dead_code)]
    pub post_args: &'vir FxHashMap<mir::Local, vir::ExprSnap<'vir>>,
    /// Whether the specs were skipped because one could not be encoded, in
    /// which case `pres`, `posts` and `pledges` are empty. Where the
    /// preconditions are a hypothesis (e.g. "the trait's precondition holds if
    /// these do"), the empty list must not stand for `true`: a consumer of
    /// another mode, such as the function's method in impure mode, may have
    /// them and assume them.
    pub skipped: bool,
}

impl<'vir> MirSpecEncOutput<'vir> {
    /// The precondition expressions, discarding their spans.
    pub fn pre_exprs(&self) -> impl Iterator<Item = vir::ExprBool<'vir>> + '_ {
        self.pres.iter().map(|(pre, _)| *pre)
    }

    /// The postcondition expressions, discarding their spans.
    pub fn post_exprs(&self) -> impl Iterator<Item = vir::ExprBool<'vir>> + '_ {
        self.posts.iter().map(|(post, _)| *post)
    }

    /// The conjunction of the pledges that a call through the trait gets (see
    /// `trait_fn::stub_pledge`), over the result `ret`, the arguments before
    /// the call `args` and after the expiry `args_later`; `None` if there are
    /// none. One with an expiry obligation is left out: a call through the
    /// trait does not establish the obligation.
    pub fn pledges_without_obligation(
        &self,
        ret: vir::LocalDeclSnap<'vir>,
        args: &[vir::LocalDeclSnap<'vir>],
        args_later: &[vir::LocalDeclSnap<'vir>],
    ) -> Option<vir::ExprBool<'vir>> {
        vir::with_vcx(|vcx| {
            let ex = |decls: &[vir::LocalDeclSnap<'vir>]| {
                decls
                    .iter()
                    .map(|&decl| vcx.mk_local_ex(decl))
                    .collect::<Vec<_>>()
            };
            let pledge_args = SpecArgs::two_state(vcx.mk_local_ex(ret), &ex(args), &ex(args_later));
            let pledges = self
                .pledges
                .iter()
                .filter(|pledge| pledge.expiry_obligation.is_none())
                .map(|pledge| pledge.expiry_postcondition.expr(pledge_args))
                .collect::<Vec<_>>();
            (!pledges.is_empty()).then(|| vcx.mk_conj(&pledges))
        })
    }
}

/// State shared by every spec encoded within one `MirSpecEnc` task.
#[derive(Clone, Copy)]
struct SpecEncCtx<'vir> {
    enc_mode: MirSpecEncMode<'vir>,
    /// The state that the specs hold in.
    state: SpecState,
    context_def_id: DefId,
    substs: ty::GenericArgsRef<'vir>,
}

/// The generic arguments of the spec item `spec_def_id`, given the arguments
/// `fn_args` of the function it specifies.
///
/// A spec item has the type and const parameters of its function in the same
/// order, so they are matched by position. Lifetimes cannot be matched this
/// way: only early-bound lifetimes get generic arguments (late-bound ones are
/// bound in the function's signature instead), and whether a lifetime is early-
/// or late-bound depends on the signature. A lifetime that only appears in the
/// function's return type is early-bound, but it is late-bound in the
/// postcondition item, which takes the result as an argument. So the spec
/// item's lifetimes are erased.
fn spec_args<'vir>(
    vcx: &'vir vir::VirCtxt<'vir>,
    fn_args: ty::GenericArgsRef<'vir>,
    spec_def_id: DefId,
) -> ty::GenericArgsRef<'vir> {
    let mut fn_args = fn_args.iter().filter(|arg| arg.as_region().is_none());
    vcx.tcx()
        .mk_args_from_iter(identity_params(vcx.tcx(), spec_def_id).iter().map(|arg| {
            if arg.as_region().is_some() {
                vcx.tcx().lifetimes.re_erased.into()
            } else {
                fn_args.next().expect(
                    "spec item with more type or const parameters than the function it specifies",
                )
            }
        }))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MirSpecEncMode<'vir> {
    /// Assumes the arguments and the result are available in local variables
    /// `_1p`, ... `_np`, and `_0p`, respectively, all of type `Ref``, i.e.,
    /// their snapshot is taken first.
    Impure,

    /// Assumes the arguments are available in local varialbes `_1s`, ... `_ns`,
    /// all of snapshot types, and the result is the result of the current
    /// function, i.e., `result` in Viper syntax.
    PureWithResult,

    /// Assumes the arguments and the result are available in local variables
    /// `_1s`, ... `_ns`, and `_0s`, respectively, all of snapshot types. In
    /// the postconditions, the arguments outside of `old` are instead their
    /// values after the call, `_1s_later`, ... `_ns_later`. The pledges are
    /// left to be reified, also over two states (see
    /// `SpecArgs::two_state`).
    ///
    /// The inputs among `shallow_inputs` (as locals of the specification,
    /// whose result follows the arguments) are only given as their shallow
    /// snapshot, of which the specification cannot read the values behind
    /// the mutable references: in the axioms of a trait method's
    /// implementation, those whose type has a deep snapshot but is a type
    /// parameter of the trait (e.g. `Self`), whose deep snapshot a call
    /// through the trait does not supply (see `TraitImplItemEnc`).
    PureWithoutResult { shallow_inputs: &'vir [mir::Local] },
}

impl TaskEncoder for MirSpecEnc {
    task_encoder::encoder_cache!(MirSpecEnc);
    const ENCODER_NAME: &'static str = "MIR spec encoder";

    type TaskDescription<'tcx> = (
        DefId, // The function annotated with specs
        DefId, // Context, i.e., where the specs are emitted
        MirSpecEncMode<'tcx>,
    );

    type OutputFullDependency<'vir> = MirSpecEncOutput<'vir>;

    type EncodingError = <MirPureEnc as TaskEncoder>::EncodingError;

    fn task_to_key<'vir>(task: &Self::TaskDescription<'vir>) -> Self::TaskKey<'vir> {
        *task
    }

    fn do_encode_full<'vir>(
        task_key: &Self::TaskKey<'vir>,
        deps: &mut TaskEncoderDependencies<'vir, Self>,
    ) -> EncodeFullResult<'vir, Self> {
        let (def_id, context_def_id, enc_mode) = *task_key;
        deps.emit_output_ref(*task_key, ())?;

        vir::with_vcx(|vcx| {
            let base_params = GParams::from(def_id);
            let context_params = GParams::from(context_def_id);
            let substs =
                find_trait_method_substs(vcx.tcx(), context_def_id, context_params.rust_params())
                    .map(|s| s.1)
                    .unwrap_or(base_params.rust_params());
            let substs = vcx.tcx().mk_args(substs);
            let substs_for = |inherited: bool| {
                // if the spec is not inherited and we are currently building the spec for the actual function we're encoding,
                // do not use substitution
                if !inherited && def_id == context_def_id {
                    context_params.rust_params()
                } else {
                    substs
                }
            };

            let local_defs = deps.require_dep::<crate::encoders::local_def::MirLocalDefEnc>(
                MirLocalDefEncTask::LocalSubsts {
                    def_id,
                    context_def_id,
                    substs: substs_for(false),
                    all_locals: false,
                },
            )?;
            let specs = deps
                .require_dep::<crate::encoders::SpecEnc>(crate::encoders::SpecEncTask { def_id })?;
            let (pres, pres_inherited) = crate::encoders::spec_items(&specs.pres);
            let (posts, posts_inherited) = crate::encoders::spec_items(&specs.posts);
            let (pledges, pledges_inherited) = crate::encoders::spec_items(&specs.pledges);
            let pre_ctx = SpecEncCtx {
                enc_mode,
                state: SpecState::Pre,
                context_def_id,
                substs: substs_for(pres_inherited),
            };
            // A pure function does not change its arguments, so its
            // postconditions hold in the state before the call.
            let is_pure = crate::encoders::is_function_pure(
                context_def_id,
                GArgs::new(context_params, context_params.rust_params()),
            );
            let post_ctx = SpecEncCtx {
                enc_mode,
                state: if is_pure {
                    SpecState::Pre
                } else {
                    SpecState::Post
                },
                context_def_id,
                substs: substs_for(posts_inherited),
            };
            let pledge_ctx = SpecEncCtx {
                enc_mode,
                state: SpecState::Expiry,
                context_def_id,
                substs: substs_for(pledges_inherited),
            };

            let local_iter = (1..=local_defs.arg_count).map(mir::Local::from);
            let all_args: FxHashMap<mir::Local, _> = match enc_mode {
                MirSpecEncMode::Impure => local_iter
                    .map(|local| (local, local_defs[local].impure_snap))
                    .collect(),
                MirSpecEncMode::PureWithResult => {
                    let result_ty = local_defs[mir::RETURN_PLACE].local_snap.ty();
                    local_iter
                        .map(|local| (local, vcx.mk_local_ex(local_defs[local].local_snap)))
                        .chain([((local_defs.arg_count + 1).into(), vcx.mk_result(result_ty))])
                        .collect()
                }
                MirSpecEncMode::PureWithoutResult { shallow_inputs } => {
                    let vars = local_defs.spec_vars(vcx, shallow_inputs);
                    local_iter
                        .zip(vars.args)
                        .chain([((local_defs.arg_count + 1).into(), vars.ret)])
                        .map(|(local, var)| (local, vcx.mk_local_ex(var)))
                        .collect()
                }
            };
            let all_args = vcx.alloc(all_args);
            let pre_args = all_args; // it should be ok to provide more keys than required

            // Encode each functional spec; one that cannot be encoded (e.g. it
            // uses an unsupported feature) is reported at its own span and
            // encoded as `None`.
            let pres: Vec<Option<(vir::ExprBool<'_>, Span)>> = pres
                .iter()
                .map(|spec_def_id| {
                    let spec = Self::encode_pure(vcx, deps, pre_ctx, *spec_def_id, "precondition")?;
                    let span = vcx.tcx().def_span(*spec_def_id);
                    // Reify *inside* the span scope: the nodes created by the
                    // reification pick up the ambient span, which makes error
                    // positions inside this precondition point at the spec.
                    let expr = vcx.with_span(span, |_| spec.reify(pre_args).downcast_ty());
                    Some((expr, span))
                })
                .collect();

            let post_args = match enc_mode {
                MirSpecEncMode::Impure => {
                    let post_args: FxHashMap<mir::Local, vir::ExprSnap<'vir>> = pre_args
                        .iter()
                        .map(|(local, arg)| (*local, vcx.mk_old_expr(arg)))
                        .chain([(
                            (local_defs.arg_count + 1).into(),
                            local_defs[mir::RETURN_PLACE].impure_snap,
                        )])
                        .collect();
                    vcx.alloc(post_args)
                }
                MirSpecEncMode::PureWithResult => all_args,
                MirSpecEncMode::PureWithoutResult { shallow_inputs } => {
                    let vars = local_defs.spec_vars(vcx, shallow_inputs);
                    let snap = |decl| vcx.mk_local_ex(decl);
                    let pre = vars.args.into_iter().map(snap).collect::<Vec<_>>();
                    let later = vars.args_later.into_iter().map(snap).collect::<Vec<_>>();
                    let result = snap(vars.ret);
                    SpecArgs::two_state(result, &pre, &later).0
                }
            };
            let posts: Vec<Option<(vir::ExprBool<'_>, Span)>> = posts
                .iter()
                .map(|spec_def_id| {
                    let span = vcx.tcx().def_span(*spec_def_id);
                    vcx.with_span(span, |vcx| {
                        let spec =
                            Self::encode_pure(vcx, deps, post_ctx, *spec_def_id, "postcondition")?;
                        vcx.handle_error("postcondition.violated:assertion.false", move |_| {
                            Some(vec![PrustiError::verification(
                                "postcondition might not hold.",
                                span.into(),
                            )])
                        });
                        let expr = spec.reify(post_args).downcast_ty();
                        let expr = expr.realloc_span();
                        Some((expr, span))
                    })
                })
                .collect();
            let pledges = pledges
                .iter()
                .map(
                    |Pledge {
                         lhs: lhs_def_id,
                         rhs: rhs_def_id,
                         ..
                     }| {
                        // Optional expiry obligation (lhs).
                        let lhs_expr = match *lhs_def_id {
                            Some(lhs_def_id) => {
                                let spec = Self::encode_pure(
                                    vcx,
                                    deps,
                                    pledge_ctx,
                                    lhs_def_id,
                                    "pledge lhs",
                                )?;
                                Some(PledgeExpr::new(vcx.alloc(spec)))
                            }
                            None => None,
                        };
                        let spec =
                            Self::encode_pure(vcx, deps, pledge_ctx, *rhs_def_id, "pledge rhs")?;
                        let rhs_expr = PledgeExpr::new(vcx.alloc(spec));
                        Some(EncodedPledge {
                            expiry_obligation: lhs_expr,
                            expiry_postcondition: rhs_expr,
                        })
                    },
                )
                .collect::<Vec<_>>();
            // A spec skipped because of `AlreadyEncoded` is not missing: a
            // re-entrant run already finished this task, and its result is
            // used instead of this one.
            deps.check_cycle()?;
            // If a spec could not be encoded, all functional specs are skipped
            // (see `encode_pure`): the remaining ones could mean something the
            // user did not write, e.g. a postcondition that holds only under a
            // missing precondition. This is decided per mode, so a spec that
            // only some modes can encode (e.g. one reading through `&mut`,
            // which the pure modes do not support) is skipped only where those
            // modes are used (see `MirSpecEncOutput::skipped`).
            let (pres, posts, pledges, skipped) = match (
                pres.into_iter().collect(),
                posts.into_iter().collect(),
                pledges.into_iter().collect(),
            ) {
                (Some(pres), Some(posts), Some(pledges)) => (pres, posts, pledges, false),
                _ => (Vec::new(), Vec::new(), Vec::new(), true),
            };
            let data = MirSpecEncOutput {
                pres,
                posts,
                pledges,
                pre_args,
                post_args,
                skipped,
            };
            Ok(((), data))
        })
    }
}

impl MirSpecEnc {
    fn encode_pure<'vir>(
        vcx: &'vir vir::VirCtxt<'vir>,
        deps: &mut TaskEncoderDependencies<'vir, Self>,
        ctx: SpecEncCtx<'vir>,
        def_id: DefId,
        type_: &str,
    ) -> Option<MirPureEncOutput<'vir>> {
        let span = vcx.tcx().def_span(def_id);
        let spec = deps.require_dep::<MirPureEnc>(crate::encoders::MirPureEncTask {
            encoding_depth: 0,
            kind: PureKind::Spec {
                context: ctx.context_def_id,
                impure: (ctx.enc_mode == MirSpecEncMode::Impure).then_some(ctx.state),
                shallow_inputs: match ctx.enc_mode {
                    MirSpecEncMode::PureWithoutResult { shallow_inputs } => shallow_inputs,
                    _ => &[],
                },
            },
            def_id,
            gargs: GArgs::new(
                GParams::from(ctx.context_def_id),
                spec_args(vcx, ctx.substs, def_id),
            ),
        });
        spec.inspect_err(|err| {
            // Not a failure of the spec; see `check_cycle` in `do_encode_full`.
            if matches!(err, EncodeFullError::AlreadyEncoded) {
                return;
            }
            crate::encoders::mir_fn::report_dep_error(vcx, err, |err| {
                let span = err.span.unwrap_or(span);
                err.report(type_.to_string(), span).add_note(
                    "all preconditions, postconditions and pledges of the function are skipped \
                     where this spec cannot be encoded",
                    None,
                )
            });
        })
        .ok()
    }
}
