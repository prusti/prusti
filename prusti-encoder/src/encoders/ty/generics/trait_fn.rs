use pcg::borrow_pcg::FunctionData;
use prusti_interface::specs::is_spec_fn;
use prusti_rustc_interface::{
    middle::{mir, ty},
    span::def_id::DefId,
};
use task_encoder::{
    EncodeFullError, EncodeFullResult, OutputRefAny, TaskEncoder, TaskEncoderDependencies,
};
use vir::{FunctionIdn, MethodIdn, ViperIdent, vir_format_identifier};

use crate::encoders::{
    FunctionCallEnc, MirLocalDefEnc, MirLocalDefEncTask, MirSpecEnc, WandEnc, WandEncTask,
    mir_fn::CallTaskDescription,
    pure::spec::MirSpecEncMode,
    ty::{
        RustTyDecomposition,
        generics::{GArgs, GParams, GenericParamsEnc, r#trait::TraitEnc, trait_impls},
        lifted::TyConstructorEnc,
        use_inhabited::TyUseInhabitedEnc,
    },
};

pub struct TraitFnEnc;

#[derive(Debug, Clone, Copy)]
pub struct TraitFnEncOutputRef<'vir> {
    pub pre_func: FunctionIdn<'vir, (vir::ManySnap, vir::ManyTyVal, vir::ManyCSnap), vir::Bool>,
    pub post_func:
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
                // TODO: old(arg) types (if applicable)
                (
                    return_type,
                    arg_types,
                    item_generics.ty_args(),
                    item_generics.const_args(),
                ),
                vir::TYPE_BOOL,
            );
            // TODO: spec functions for each pledge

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
            // For the trait methods without one, they are reported here; the
            // stub does not use them, and each call reports its own failure.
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
                (def_id, def_id, MirSpecEncMode::PureWithoutResult),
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
            let post_func_call = post_func.call()(
                vcx.mk_local_ex(func_ret),
                func_arg_exprs,
                item_generics.ty_exprs(),
                item_generics.const_exprs(),
            );
            // Impls may weaken the preconditions, so a call can be valid
            // outside them; the trait's postconditions are only promised
            // where they held. `post_func` receives the arguments' pre-state.
            axioms.push(vcx.mk_domain_axiom(
                vir_format_identifier!(
                    vcx,
                    "{trait_name}_fn_post_{item_name}_base",
                ),
                vir::expr! {
                    forall [func_ret], ..[func_args], ..[item_generics.ty_decls()], ..[item_generics.const_decls()] :: {[post_func_call]}
                        (post_func_call) ==> ((pres) ==> (posts))
                },
            ));

            if let Some(pure_function) = call_stub_pure_function {
                let mut stub_posts = Vec::new();
                stub_posts.push(post_func.call()(
                    vcx.mk_result(local_defs.snap_ty_return()),
                    vcx.alloc_slice(
                        &local_defs
                            .args()
                            .map(|arg| vcx.mk_local_ex(arg.local_snap))
                            .collect::<Vec<_>>(),
                    ),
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

            // The method stub, for calls in impure code.
            {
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
                // Like a regular method, the stub takes (and returns) what the
                // arguments and the result point to, and the wands that give
                // back what the result borrows. The deep snapshots passed to
                // the pre- and postcondition functions below read it.
                let wands = deps.require_dep::<WandEnc>(WandEncTask {
                    data: FunctionData::new(def_id),
                })?;
                stub_pres.extend(wands.indirect_pres(vcx, &local_defs, deps));
                stub_posts.extend(wands.indirect_posts(vcx, &local_defs, deps));
                stub_posts.extend(wands.wand_posts(vcx, &local_defs, deps));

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
                // TODO: mutable arguments should also have a post-state
                stub_posts.push(post_func.call()(
                    local_defs.ret().impure_snap,
                    vcx.alloc_slice(
                        &local_defs
                            .args()
                            .map(|arg| vcx.mk_old_expr(arg.impure_snap))
                            .collect::<Vec<_>>(),
                    ),
                    item_generics.ty_exprs(),
                    item_generics.const_exprs(),
                ));

                if is_pure {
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
            }

            let trait_domain = vcx.mk_domain(
                vir_format_identifier!(vcx, "trait_fns_{trait_name}_{item_name}"),
                &[],
                vcx.alloc_slice(&axioms),
                vcx.alloc_slice(&dom_funcs),
                None,
            );

            Ok(((trait_domain, funcs, methods), ()))
        })
    }
}
