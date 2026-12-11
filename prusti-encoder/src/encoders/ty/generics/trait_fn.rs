use pcg::borrow_pcg::{FunctionData, GeneralizedLifetime, region_projection::ExtractRegionsCtxt};
use prusti_interface::specs::is_spec_fn;
use prusti_rustc_interface::{
    index::IndexVec,
    middle::{mir, ty},
    span::def_id::DefId,
};
use task_encoder::{
    EncodeFullError, EncodeFullResult, OutputRefAny, TaskEncoder, TaskEncoderDependencies,
};
use vir::{CastType, FunctionIdn, HasType, MethodIdn, ViperIdent, vir_format_identifier};

use crate::encoders::{
    FunctionCallEnc, MirLocalDefEnc, MirLocalDefEncTask, MirSpecEnc, TyUsePureEnc, WandEnc,
    WandEncOutput, WandEncTask, WandPledges,
    impure::fn_wand::WandData,
    mir_fn::CallTaskDescription,
    mir_pure::{ExprInput, MirPureEncOutput},
    pure::spec::{EncodedPledge, MirSpecEncMode, PledgeExpr},
    ty::{
        RustTyDecomposition,
        generics::{GArgs, GArgsTyEnc, GParams, GenericParamsEnc, r#trait::TraitEnc, trait_impls},
        lifted::TyConstructorEnc,
        use_impure::MutRefReferentRead,
        use_inhabited::TyUseInhabitedEnc,
        use_pure::TyUsePure,
    },
};

pub struct TraitFnEnc;

#[derive(Debug, Clone, Copy)]
pub struct TraitFnEncOutputRef<'vir> {
    pub pre_func: FunctionIdn<'vir, (vir::ManySnap, vir::ManyTyVal, vir::ManyCSnap), vir::Bool>,
    /// Takes the result, then the arguments before the call, then the
    /// arguments after it (see `LaterSnap`).
    pub post_func:
        FunctionIdn<'vir, (vir::Snap, vir::ManySnap, vir::ManyTyVal, vir::ManyCSnap), vir::Bool>,
    /// The pledges of a call through the trait: takes the result just before
    /// its borrow expires, then the arguments before the call, then the
    /// arguments after the expiry (see `stub_pledge`).
    pub pledge_func:
        FunctionIdn<'vir, (vir::Snap, vir::ManySnap, vir::ManyTyVal, vir::ManyCSnap), vir::Bool>,
    pub call_stub_impure: MethodIdn<'vir, (vir::ManyRef, vir::ManyTyVal, vir::ManyCSnap)>,
    pub call_stub_pure_function:
        Option<FunctionIdn<'vir, (vir::ManySnap, vir::ManyTyVal, vir::ManyCSnap), vir::Snap>>,
}

impl<'vir> OutputRefAny for TraitFnEncOutputRef<'vir> {}

impl TaskEncoder for TraitFnEnc {
    task_encoder::encoder_cache!(TraitFnEnc);
    const ENCODER_NAME: &'static str = "trait fn encoder";

    fn task_to_key<'vir>(task: &Self::TaskDescription<'vir>) -> Self::TaskKey<'vir> {
        *task
    }

    type TaskDescription<'vir> = DefId;

    type OutputRef<'vir> = TraitFnEncOutputRef<'vir>;
    /// The pledges that the wands of a call of the stub carry (see
    /// `stub_pledge`), for the caller to apply the wands the stub gives.
    type OutputFullDependency<'vir> = WandPledges<'vir>;
    type OutputFullLocal<'vir> = (
        vir::Domain<'vir>,
        Vec<vir::Function<'vir>>,
        Vec<vir::Method<'vir>>,
    );

    fn emit_outputs<'vir>(program: &mut task_encoder::Program<'vir>) {
        for (dom, funcs, methods) in Self::all_outputs_local(program) {
            program.add_domain(dom);
            // The call stub of a pure trait method stands for the calls the
            // user writes.
            for func in funcs {
                program.add_user_function(func);
            }
            for method in methods {
                program.add_method(method);
            }
        }
    }

    fn do_encode_full<'vir>(
        task_key: &Self::TaskKey<'vir>,
        deps: &mut TaskEncoderDependencies<'vir, Self>,
    ) -> EncodeFullResult<'vir, Self> {
        vir::with_vcx(|vcx| {
            let tcx = vcx.tcx();

            let assoc_item = tcx
                .opt_associated_item(*task_key)
                .expect("task key should be the associated item of a trait");
            let def_id = assoc_item.def_id;
            let span = vcx.tcx().def_span(def_id);
            assert!(matches!(assoc_item.kind, ty::AssocKind::Fn { .. }));
            assert_eq!(def_id, *task_key);

            // Prusti specifications on trait methods emit additional spec-
            // only fn items (with default implementations). These should never
            // be passed here, even though they are part of the trait as far as
            // Rust typing is concerned.
            assert!(!is_spec_fn(tcx, def_id));

            let trait_def_id = assoc_item
                .trait_container(tcx)
                .expect("task key should be the associated item of a trait");

            let trait_name = ViperIdent::from_def_id(vcx, trait_def_id);

            let mut axioms = Vec::new();
            let mut funcs = Vec::new();
            let mut dom_funcs = Vec::new();
            let mut methods = Vec::new();

            // item_generics also includes parameters of trait itself
            let item_params = GParams::from(def_id);
            let item_generics = deps.require_dep::<GenericParamsEnc>(item_params)?;
            let item_name = ViperIdent::from_def_id(vcx, def_id);

            let local_defs = deps.require_dep::<MirLocalDefEnc>(MirLocalDefEncTask::Local {
                def_id,
                all_locals: false,
            })?;
            let arg_count = local_defs.arg_count + 1;
            let arg_types = vcx.alloc_slice(&local_defs.snap_ty_args().collect::<Vec<_>>());
            let two_state_arg_types = vcx.alloc_slice(&[arg_types, arg_types].concat());
            let return_type = local_defs.snap_ty_return();
            let ref_args = vcx.alloc_slice(&vec![vir::TYPE_REF; arg_count]);

            let is_pure = crate::encoders::is_function_pure(
                def_id,
                GArgs::new(item_params, item_params.rust_params()),
            );

            let pre_func = FunctionIdn::new(
                vir_format_identifier!(vcx, "{trait_name}_fn_pre_{item_name}"),
                (
                    arg_types,
                    item_generics.ty_args(),
                    item_generics.const_args(),
                ),
                vir::TYPE_BOOL,
            );
            let post_func = FunctionIdn::new(
                vir_format_identifier!(vcx, "{trait_name}_fn_post_{item_name}"),
                (
                    return_type,
                    two_state_arg_types,
                    item_generics.ty_args(),
                    item_generics.const_args(),
                ),
                vir::TYPE_BOOL,
            );
            let pledge_func = FunctionIdn::new(
                vir_format_identifier!(vcx, "{trait_name}_fn_pledge_{item_name}"),
                (
                    return_type,
                    two_state_arg_types,
                    item_generics.ty_args(),
                    item_generics.const_args(),
                ),
                vir::TYPE_BOOL,
            );

            let call_stub_impure = MethodIdn::new(
                vir_format_identifier!(vcx, "{trait_name}_m_stub_{item_name}"),
                (
                    ref_args,
                    item_generics.ty_args(),
                    item_generics.const_args(),
                ),
            );
            let call_stub_pure_function = is_pure.then(|| {
                FunctionIdn::new(
                    vir_format_identifier!(vcx, "{trait_name}_fn_stub_{item_name}"),
                    (
                        arg_types,
                        item_generics.ty_args(),
                        item_generics.const_args(),
                    ),
                    return_type,
                )
            });
            deps.emit_output_ref(
                *task_key,
                TraitFnEncOutputRef {
                    pre_func,
                    post_func,
                    pledge_func,
                    call_stub_impure,
                    call_stub_pure_function,
                },
            )?;
            // The stubs' semantics are given by the impls' axioms; require the
            // trait so that its impls' condition/axiom triggers are registered
            // (foreign traits are not encoded by `encode_all_in_crate`).
            deps.require_ref::<TraitEnc>(trait_def_id)?;
            // Wands that cannot be generated are reported at the method by
            // `MethodEnc`, which `encode_all_in_crate` runs for the functions
            // with a local body, trait methods with a default body included.
            // For the trait methods without one, they are reported here. The
            // method stub below needs them, so its encoding fails as well, and
            // each call reports its own failure.
            let has_body = tcx.defaultness(def_id).has_value();
            if !(def_id.is_local() && has_body) {
                let wands_task = WandEncTask {
                    data: FunctionData::new(def_id),
                };
                match deps.require_dep::<WandEnc>(wands_task) {
                    Ok(_) => {}
                    Err(EncodeFullError::AlreadyEncoded) => {
                        return Err(EncodeFullError::AlreadyEncoded);
                    }
                    // The encoding goes on, so the proof that the error was
                    // reported is not needed.
                    Err(err) => {
                        let _ = WandEnc::report_failure(vcx, def_id, &err);
                    }
                }
            }
            dom_funcs.push(vcx.mk_domain_function(pre_func, false, None));
            dom_funcs.push(vcx.mk_domain_function(post_func, false, None));
            dom_funcs.push(vcx.mk_domain_function(pledge_func, false, None));

            // The stub emitted below is only useful together with the axioms
            // bridging the abstract pre/post functions to concrete impl
            // specs. Unlock, per impl of the trait, the axioms of just the
            // item implementing this function once the impl's constructor
            // keys are requested - the same gating as the impl's condition
            // (see `TraitEnc`), but calling a trait function must not pull in
            // the trait's whole machinery. An impl that inherits a pure
            // default body instead unlocks the axiom stating that body at its
            // trait refs. Only final definitions are assumed (see
            // `final_leaf_def`).
            for impl_did in trait_impls::implementing_impls(tcx, trait_def_id) {
                let Some(leaf) = trait_impls::final_leaf_def(tcx, impl_did, def_id) else {
                    continue;
                };
                let keys = trait_impls::impl_unlock_keys(impl_did);
                let impl_span = tcx.def_span(impl_did);
                if !leaf.defining_node.is_from_trait() {
                    let item_did = leaf.item.def_id;
                    TyConstructorEnc::on_all_requested(keys, move || {
                        let _ = trait_impls::TraitImplItemEnc::encode(
                            (impl_did, item_did),
                            false,
                            impl_span,
                        );
                    });
                } else if has_body && is_pure {
                    TyConstructorEnc::on_all_requested(keys, move || {
                        let _ = trait_impls::TraitImplDefaultFnEnc::encode(
                            (impl_did, def_id),
                            false,
                            impl_span,
                        );
                    });
                }
            }

            let func_args = local_defs.local_decl_args().collect::<Vec<_>>();
            let func_arg_exprs = vcx.alloc_slice(
                &func_args
                    .iter()
                    .map(|arg| vcx.mk_local_ex(arg))
                    .collect::<Vec<_>>(),
            );
            let func_ret = local_defs.local_decl_ret();

            let spec = deps.require_dep_spanned::<MirSpecEnc>(
                (
                    def_id,
                    def_id,
                    MirSpecEncMode::PureWithoutResult {
                        shallow_inputs: &[],
                    },
                ),
                span,
            )?;
            let pres = vcx.mk_conj(&spec.pre_exprs().collect::<Vec<_>>());
            let pre_func_call = pre_func.call()(
                func_arg_exprs,
                item_generics.ty_exprs(),
                item_generics.const_exprs(),
            );
            // Skipped preconditions establish nothing: an impl may still
            // assume them.
            if !spec.skipped {
                axioms.push(vcx.mk_domain_axiom(
                    vir_format_identifier!(
                        vcx,
                        "{trait_name}_fn_pre_{item_name}_base",
                    ),
                    vir::expr! {
                        forall ..[func_args], ..[item_generics.ty_decls()], ..[item_generics.const_decls()] :: {[pre_func_call]}
                            (pres) ==> (pre_func_call)
                    },
                ));
            }
            // A default body is not part of the trait's contract: impls may
            // override it with a different result.
            let posts = vcx.mk_conj(&spec.post_exprs().collect::<Vec<_>>());
            let func_args_later = local_defs.local_decl_args_later().collect::<Vec<_>>();
            let two_state_arg_exprs = vcx.alloc_slice(
                &func_args
                    .iter()
                    .chain(&func_args_later)
                    .map(|arg| vcx.mk_local_ex(arg))
                    .collect::<Vec<_>>(),
            );
            let post_func_call = post_func.call()(
                vcx.mk_local_ex(func_ret),
                two_state_arg_exprs,
                item_generics.ty_exprs(),
                item_generics.const_exprs(),
            );
            // Impls may weaken the preconditions, so a call can be valid
            // outside them; the trait's postconditions are only promised
            // where they held.
            axioms.push(vcx.mk_domain_axiom(
                vir_format_identifier!(
                    vcx,
                    "{trait_name}_fn_post_{item_name}_base",
                ),
                vir::expr! {
                    forall [func_ret], ..[func_args], ..[func_args_later], ..[item_generics.ty_decls()], ..[item_generics.const_decls()] :: {[post_func_call]}
                        (post_func_call) ==> ((pres) ==> (posts))
                },
            ));

            // The trait's own pledges, for a call through the trait (see
            // `stub_pledge`). Every impl satisfies them: it inherits them
            // (declaring its own is unsupported, see
            // `report_pledge_refinement_error`), or the default body, which
            // is verified against them.
            if let Some(pledges) =
                spec.pledges_without_obligation(func_ret, &func_args, &func_args_later)
            {
                let pledge_func_call = pledge_func.call()(
                    vcx.mk_local_ex(func_ret),
                    two_state_arg_exprs,
                    item_generics.ty_exprs(),
                    item_generics.const_exprs(),
                );
                axioms.push(vcx.mk_domain_axiom(
                    vir_format_identifier!(vcx, "{trait_name}_fn_pledge_{item_name}_base"),
                    vir::expr! {
                        forall [func_ret], ..[func_args], ..[func_args_later], ..[item_generics.ty_decls()], ..[item_generics.const_decls()] :: {[pledge_func_call]}
                            (pledge_func_call) ==> ((pres) ==> (pledges))
                    },
                ));
            }

            if let Some(pure_function) = call_stub_pure_function {
                let mut stub_posts = Vec::new();
                // A pure function cannot change its arguments.
                let args = local_defs
                    .args()
                    .map(|arg| vcx.mk_local_ex(arg.local_snap))
                    .collect::<Vec<_>>();
                stub_posts.push(post_func.call()(
                    vcx.mk_result(local_defs.snap_ty_return()),
                    vcx.alloc_slice(&[args.as_slice(), &args].concat()),
                    item_generics.ty_exprs(),
                    item_generics.const_exprs(),
                ));

                // If the call succeeds, then its return type is definitely inhabited
                // See tests/verify/pass/extern-spec/module-arg.rs
                let ret_ty = tcx
                    .instantiate_and_normalize_erasing_regions(
                        ty::GenericArgs::identity_for_item(tcx, def_id),
                        ty::TypingEnv::post_analysis(tcx, def_id),
                        tcx.fn_sig(def_id),
                    )
                    .skip_binder()
                    .output();
                let ret_ty = RustTyDecomposition::from_ty(ret_ty, def_id);
                stub_posts.push(deps.require_ref::<TyUseInhabitedEnc>(ret_ty)?.inhabited());
                // stub_posts.push(local_defs.ret().inhabited);

                funcs.push(vcx.mk_function(
                    pure_function,
                    (
                        &func_args,
                        item_generics.ty_decls(),
                        item_generics.const_decls(),
                    ),
                    &[],
                    vcx.alloc_slice(&stub_posts),
                    None,
                    None,
                ));
            }

            // The method stub, for calls in impure code. Like a regular
            // method, it takes (and returns) what the arguments and the result
            // point to, and the wands that give back what the result borrows.
            // Without its wands it has no sound contract, so it is not emitted;
            // the failure is reported at the impls' methods and at each call
            // (see `MethodCallEnc`), and the rest of the trait function does
            // not depend on it.
            let wands = match deps.require_dep::<WandEnc>(WandEncTask {
                data: FunctionData::new(def_id),
            }) {
                Ok(wands) => Some(wands),
                Err(err @ EncodeFullError::AlreadyEncoded) => return Err(err),
                Err(_) => None,
            };
            let wand_pledges;
            if let Some(wands) = wands {
                let mut stub_pres = Vec::new();
                let mut stub_posts = Vec::new();
                let mut args = Vec::with_capacity(arg_count + item_params.count());
                for arg_idx in (0..arg_count).map(mir::Local::from) {
                    let name_p = local_defs[arg_idx].local.name;
                    args.push(vir::vir_local_decl! { vcx; [name_p] : Ref });
                    if arg_idx != mir::RETURN_PLACE {
                        stub_pres.push(local_defs[arg_idx].impure_pred);
                    }
                }
                stub_posts.push(local_defs[mir::RETURN_PLACE].impure_pred);
                // The deep snapshots passed to the pre- and postcondition
                // functions below read what the wands' resources hold.
                stub_pres.extend(wands.indirect_pres(vcx, &local_defs, deps));
                stub_posts.extend(wands.indirect_posts(vcx, &local_defs, deps));
                // The wands carry the pledge of a call through the trait in
                // place of the function's own, which only its default body, if
                // any, establishes: the impl a call resolves to is unknown. It
                // refers to a single expiry, so it needs a single wand. It is
                // attached even if the trait has no pledges, since the impls'
                // own pledges constrain it too (see `TraitImplItemEnc`).
                let stub_pledge = match wands.viper_wands().as_slice() {
                    [wand] => Some(stub_pledge(vcx, deps, def_id, pledge_func, &wands, wand)?),
                    _ => None,
                };
                wand_pledges = WandPledges::Replaced(stub_pledge);
                stub_posts.extend(wands.wand_posts(vcx, &local_defs, wand_pledges, deps));

                stub_pres.push(pre_func.call()(
                    vcx.alloc_slice(
                        &local_defs
                            .args()
                            .map(|arg| arg.impure_snap)
                            .collect::<Vec<_>>(),
                    ),
                    item_generics.ty_exprs(),
                    item_generics.const_exprs(),
                ));
                // The arguments after the call: what the result borrows is only
                // given back once the borrow expires.
                let sig = wands.fn_sig(vcx, None);
                let blocked = wands.input_lifetimes(vcx, wands.blocked_inputs());
                let pre_args = local_defs
                    .args()
                    .map(|arg| vcx.mk_old_expr(arg.impure_snap))
                    .collect::<Vec<_>>();
                let mut later_args = Vec::with_capacity(pre_args.len());
                for (idx, (pre, decl)) in pre_args.iter().zip(&func_args_later).enumerate() {
                    let local = mir::Local::from_usize(idx + 1);
                    let held = |lifetime| !blocked.contains(&(local, lifetime));
                    let later = LaterSnap::new(deps, sig.inputs()[idx], def_id, &held, false)?;
                    later_args.push((later.snap(*pre), *decl));
                }
                stub_posts.push(with_unknowns(vcx, &later_args, |later_args| {
                    post_func.call()(
                        local_defs.ret().impure_snap,
                        vcx.alloc_slice(&[pre_args.as_slice(), later_args].concat()),
                        item_generics.ty_exprs(),
                        item_generics.const_exprs(),
                    )
                }));

                if is_pure {
                    // Pure code cannot change what the arguments point to (cf.
                    // `MethodEnc`).
                    stub_posts.extend(wands.unchanged_input_posts(vcx, &local_defs, deps));
                    // The result of a pure trait method is the pure stub's
                    // application (cf. the same tie in `MethodEnc`).
                    let pure_func = deps.require_dep::<FunctionCallEnc>(
                        CallTaskDescription::new(def_id, item_params.rust_params(), def_id),
                    )?;
                    stub_posts.push(
                        vcx.mk_eq_expr(
                            local_defs.ret().impure_snap,
                            pure_func.call_pure(
                                local_defs
                                    .args()
                                    .map(|arg| vcx.mk_old_expr(arg.impure_snap))
                                    .collect(),
                            ),
                        ),
                    );
                }

                methods.push(vcx.mk_method(
                    call_stub_impure,
                    (
                        args.as_slice(),
                        item_generics.ty_decls(),
                        item_generics.const_decls(),
                    ),
                    &[],
                    vcx.alloc_slice(&stub_pres),
                    vcx.alloc_slice(&stub_posts),
                    None,
                ));
            } else {
                wand_pledges = WandPledges::Replaced(None);
            }

            let trait_domain = vcx.mk_domain(
                vir_format_identifier!(vcx, "trait_fns_{trait_name}_{item_name}"),
                &[],
                vcx.alloc_slice(&axioms),
                vcx.alloc_slice(&dom_funcs),
                None,
            );

            Ok(((trait_domain, funcs, methods), wand_pledges))
        })
    }
}

/// How the value of an argument (or the result) of a trait function in a
/// later state (after the call, or when a borrow of the result expires) is
/// obtained from its snapshot in an earlier state, for the specifications
/// over two states in the trait's axioms.
#[derive(Clone)]
pub(crate) enum LaterSnap<'vir> {
    /// The type holds no value behind a mutable reference (it constructs no
    /// deep snapshot), so the snapshot does not change.
    Unchanged,
    /// A mutable reference whose referent is held then: its address and
    /// pointer metadata, with the referent's value then (with `at_lhs`, in
    /// the state of the left-hand side of the enclosing wand, i.e. just
    /// before the borrow expires).
    Rebuilt {
        ref_ty: TyUsePure<'vir>,
        referent: MutRefReferentRead<'vir>,
        at_lhs: bool,
    },
    /// A struct whose referents are held then, built from its fields in the
    /// later state. Its deep snapshot holds the deep snapshot only of its
    /// fields that are mutable references (see
    /// `RustTyData::has_deep_snapshot`), and the shallow snapshot of the
    /// others, so each field is either `Rebuilt` or `Unchanged`.
    Struct {
        ty: TyUsePure<'vir>,
        fields: Vec<LaterSnap<'vir>>,
    },
    /// Unknown, except outside the values behind mutable references, which
    /// do not change: the referents are not held then (e.g. they are borrowed
    /// by the result), or the type is an enum, whose deep snapshot is not
    /// rebuilt. `to_shallow` converts the deep snapshot into the shallow one.
    Unknown {
        to_shallow: FunctionIdn<'vir, vir::CSnap, vir::CSnap>,
    },
}

/// The value of an argument (or the result) in a later state (see
/// `LaterSnap`).
pub(crate) enum LaterValue<'vir, Curr, Next> {
    Known(vir::ExprGenSnap<'vir, Curr, Next>),
    /// Unknown, except that it has the same shallow snapshot as `earlier`.
    Unknown {
        earlier: vir::ExprGenSnap<'vir, Curr, Next>,
        to_shallow: FunctionIdn<'vir, vir::CSnap, vir::CSnap>,
    },
}

impl<'vir> LaterSnap<'vir> {
    /// For a value of type `ty` (in the context of `def_id`), where `held`
    /// tells for each lifetime in `ty` whether the referents of that lifetime
    /// are held in the later state.
    pub(crate) fn new<E: TaskEncoder>(
        deps: &mut TaskEncoderDependencies<'vir, E>,
        ty: ty::Ty<'vir>,
        def_id: DefId,
        held: &impl Fn(GeneralizedLifetime<'vir>) -> bool,
        at_lhs: bool,
    ) -> Result<Self, EncodeFullError<'vir, E>> {
        let decomp = RustTyDecomposition::from_ty(ty, def_id);
        if !decomp.ty.has_deep_snapshot {
            return Ok(Self::Unchanged);
        }
        let unknown = |deps: &mut TaskEncoderDependencies<'vir, E>| {
            Ok(Self::Unknown {
                to_shallow: deps
                    .require_ref::<TyUsePureEnc>(decomp)?
                    .to_shallow
                    .unwrap(),
            })
        };
        let tcx = vir::with_vcx(|vcx| vcx.tcx());
        let is_mut_ref =
            |ty: ty::Ty<'vir>| matches!(ty.kind(), ty::TyKind::Ref(.., ty::Mutability::Mut));
        if let ty::TyKind::Adt(adt, args) = ty.kind() {
            if !adt.is_struct() {
                return unknown(deps);
            }
            // Whether the struct's deep snapshot holds a field's deep snapshot
            // depends on the field's declared type, not on the type arguments.
            let identity = ty::GenericArgs::identity_for_item(tcx, adt.did());
            let mut fields = Vec::new();
            for field in &adt.non_enum_variant().fields {
                if !is_mut_ref(field.ty(tcx, identity).skip_normalization()) {
                    fields.push(Self::Unchanged);
                    continue;
                }
                let field_ty = field.ty(tcx, args).skip_normalization();
                match Self::new(deps, field_ty, def_id, held, at_lhs)? {
                    Self::Unknown { .. } => return unknown(deps),
                    field => fields.push(field),
                }
            }
            return Ok(Self::Struct {
                ty: deps.require_dep::<TyUsePureEnc>(decomp)?,
                fields,
            });
        }
        // The deep snapshot of the referent reads the referents of the regions
        // in the reference's type. The snapshot of a type parameter is
        // shallow, so the lifetimes in one (`RegionsIn`) are not read.
        let lifetimes: IndexVec<_, GeneralizedLifetime<'vir>> = tcx.extract_regions(ty);
        let read_held = lifetimes
            .into_iter()
            .filter(|lifetime| matches!(lifetime, GeneralizedLifetime::Region(_)))
            .all(held);
        if !is_mut_ref(ty) || !read_held {
            return unknown(deps);
        }
        Ok(Self::Rebuilt {
            ref_ty: deps.require_dep::<TyUsePureEnc>(decomp)?,
            referent: MutRefReferentRead::new(deps, decomp)?,
            at_lhs,
        })
    }

    /// The value in the later state, given the snapshot `earlier`.
    pub(crate) fn snap<Curr, Next>(
        &self,
        earlier: vir::ExprGenSnap<'vir, Curr, Next>,
    ) -> LaterValue<'vir, Curr, Next> {
        match *self {
            Self::Unchanged => LaterValue::Known(earlier),
            Self::Rebuilt {
                ref_ty,
                referent,
                at_lhs,
            } => vir::with_vcx(|vcx| {
                let ref_ty = ref_ty.expect_mutref();
                let earlier = earlier.downcast_ty();
                let addr = ref_ty.deref_access(earlier);
                let metadata = ref_ty.metadata_access(earlier);
                let mut value = referent.read(addr);
                if at_lhs {
                    value = vcx.mk_old_lhs_expr(value);
                }
                LaterValue::Known(ref_ty.prim_to_snap(addr, metadata, value).upcast_ty())
            }),
            Self::Struct { ty, ref fields } => {
                let ty = ty.expect_structlike();
                let earlier = earlier.downcast_ty();
                let snaps = ty
                    .fields
                    .iter()
                    .zip(fields)
                    .map(
                        |(accessor, field)| match field.snap(accessor.read(earlier)) {
                            LaterValue::Known(snap) => snap,
                            LaterValue::Unknown { .. } => {
                                unreachable!(
                                    "the field of a struct with a deep snapshot is unknown"
                                )
                            }
                        },
                    )
                    .collect();
                LaterValue::Known(ty.field_snaps_to_snap(snaps).upcast_ty())
            }
            Self::Unknown { to_shallow } => LaterValue::Unknown {
                earlier,
                to_shallow,
            },
        }
    }
}

/// `f(values)`, where each unknown value is a fresh one: a variable, named
/// after the given declaration, bound by an existential quantifier. It is
/// only constrained to agree with its earlier value outside the values behind
/// mutable references, which is all that is known about it, so a
/// specification constraining it cannot contradict anything.
pub(crate) fn with_unknowns<'vir, Curr: 'vir, Next: 'vir>(
    vcx: &'vir vir::VirCtxt<'vir>,
    values: &[(LaterValue<'vir, Curr, Next>, vir::LocalDeclSnap<'vir>)],
    f: impl FnOnce(&[vir::ExprGenSnap<'vir, Curr, Next>]) -> vir::ExprGenBool<'vir, Curr, Next>,
) -> vir::ExprGenBool<'vir, Curr, Next> {
    let mut unknowns = Vec::new();
    let mut constraints = Vec::new();
    let values = values
        .iter()
        .map(|(value, decl)| match *value {
            LaterValue::Known(value) => value,
            LaterValue::Unknown {
                earlier,
                to_shallow,
            } => {
                let name = vir::vir_format!(vcx, "{}_unknown", decl.name);
                let unknown = vcx.mk_local_decl(name, decl.ty());
                unknowns.push(unknown);
                let unknown = vcx.mk_local_ex(unknown);
                constraints.push(vcx.mk_eq_expr(
                    to_shallow.call()(unknown.downcast_ty()),
                    to_shallow.call()(earlier.downcast_ty()),
                ));
                unknown
            }
        })
        .collect::<Vec<_>>();
    let body = vcx.mk_conj(&[vcx.mk_conj(&constraints), f(&values)]);
    vcx.mk_exists_expr(vcx.alloc_slice(&unknowns), &[], body)
}

/// The pledge of a call through the trait function `def_id`, for its wand
/// `wand` (of `wands`): `pledge_func(result, args,
/// args_later)`, with the result just before its borrow expires and the
/// arguments after that (see `LaterSnap`). The impls' axioms define
/// `fn_pledge` (see `TraitImplItemEnc`).
///
/// Only the result and the arguments are read when reifying (as for
/// `PledgeExpr::pledge_args`), so that at a call site the callee's generics
/// in the rest of the expression are substituted.
fn stub_pledge<'vir, E: TaskEncoder>(
    vcx: &'vir vir::VirCtxt<'vir>,
    deps: &mut TaskEncoderDependencies<'vir, E>,
    def_id: DefId,
    pledge_func: FunctionIdn<
        'vir,
        (vir::Snap, vir::ManySnap, vir::ManyTyVal, vir::ManyCSnap),
        vir::Bool,
    >,
    wands: &WandEncOutput<'vir>,
    wand: &WandData<'vir>,
) -> Result<EncodedPledge<'vir>, EncodeFullError<'vir, E>> {
    let params = GParams::from(def_id);
    let generics = deps.require_dep::<GArgsTyEnc>(GArgs::new(params, params.rust_params()))?;
    let local_defs = deps.require_dep::<MirLocalDefEnc>(MirLocalDefEncTask::Local {
        def_id,
        all_locals: false,
    })?;
    let sig = wands.fn_sig(vcx, None);
    let given_back = wands.input_lifetimes(vcx, wand.given_back());
    let read = |local: mir::Local, ty: vir::TypeSnap<'vir>| {
        vcx.mk_lazy_expr(
            "stub_pledge_arg",
            ty,
            Box::new(move |_vcx, lctx: ExprInput<'vir>| lctx.inputs[&local].kind),
        )
    };
    let pre = local_defs
        .args()
        .enumerate()
        .map(|(idx, arg)| read(mir::Local::from_usize(idx + 1), arg.local_snap.ty()))
        .collect::<Vec<_>>();
    let result = read(
        mir::Local::from_usize(pre.len() + 1),
        local_defs.snap_ty_return(),
    );
    let mut values = vec![(
        LaterSnap::new(deps, sig.output(), def_id, &|_| true, true)?.snap(result),
        local_defs.local_decl_ret(),
    )];
    for (idx, (pre, decl)) in pre
        .iter()
        .zip(local_defs.local_decl_args_later())
        .enumerate()
    {
        let local = mir::Local::from_usize(idx + 1);
        let held = |lifetime| given_back.contains(&(local, lifetime));
        let later = LaterSnap::new(deps, sig.inputs()[idx], def_id, &held, false)?;
        values.push((later.snap(*pre), decl));
    }
    let expr = with_unknowns(vcx, &values, |values| {
        pledge_func.call()(
            values[0],
            vcx.alloc_slice(&[pre.as_slice(), &values[1..]].concat()),
            generics.get_ty(),
            generics.get_const(),
        )
    });
    let inputs = (1..=pre.len() + 1).map(mir::Local::from_usize).collect();
    let expr = MirPureEncOutput::from_expr(def_id, inputs, expr.upcast_ty());
    Ok(EncodedPledge {
        expiry_obligation: None,
        expiry_postcondition: PledgeExpr::new(vcx.alloc(expr)),
    })
}
