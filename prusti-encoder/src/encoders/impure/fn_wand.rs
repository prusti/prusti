use crate::encoders::{
    EncodeResult, ImpureEncVisitor, MirLocalDefEncOutput, MirSpecEnc,
    mir_fn::{RustSignature, report_dep_error},
    pure::spec::{EncodedPledge, MirSpecEncMode, PledgeExpr, SpecArgs},
    ty::{
        RustTyDecomposition,
        generics::{GArgs, GArgsTyEnc, GParams, GenericParamsEnc},
        indirect::{
            IndirectPredicatesEnc, IndirectPredicatesEncOutputRef, frame_order,
            projection_for_generalized_idx,
        },
    },
};
use pcg::borrow_pcg::{
    FunctionData, FunctionShape, FunctionShapeInput, FunctionShapeNode, FunctionShapeOutput,
    GeneralizedLifetime, MakeFunctionShapeError,
    region_projection::{ExtractRegionsCtxt, Generalized},
    state::BorrowsState,
};
use prusti_interface::PrustiError;
use prusti_rustc_interface::{
    data_structures::fx::{FxHashMap, FxHashSet},
    index::IndexVec,
    middle::{mir, ty},
    span::def_id::DefId,
};
use task_encoder::{EncodeFullError, EncodeFullResult, TaskEncoder, TaskEncoderDependencies};
use vir::{CastType, HasType};

/// Encodes the magic wands given a function signature.
pub struct WandEnc;

impl WandEnc {
    /// Reports the failure `err` to generate the wands of the function
    /// `def_id` at the function, and returns the proof that it was reported.
    pub(crate) fn report_failure<'vir, E: TaskEncoder + ?Sized>(
        vcx: &'vir vir::VirCtxt<'vir>,
        def_id: DefId,
        err: &EncodeFullError<'vir, E>,
    ) -> vir::Reported {
        let name = vcx.tcx().def_path_str(def_id);
        report_dep_error(vcx, err, |err| {
            err.report(format!("method `{name}`"), vcx.tcx().def_span(def_id))
        })
    }
}

impl<'vir, E: TaskEncoder> ImpureEncVisitor<'vir, '_, E> {
    pub fn package_wands(
        &mut self,
        final_borrow_state: &BorrowsState<'_, 'vir>,
    ) -> EncodeResult<'vir, Vec<vir::Stmt<'vir>>, E> {
        let mut wand_packages = Vec::new();
        let label = self.new_label("package_post");
        let result = self.local_defs[mir::RETURN_PLACE].impure_snap;
        let result = self.vcx.mk_local_labelled_old_expr(result, label);
        let args = self
            .local_defs
            .args()
            .map(|a| self.vcx.mk_old_expr(a.impure_snap));
        let args = PledgeExpr::pledge_args(result, args);

        for wand_data in self.wands.viper_wands() {
            let Some(wand) = self.wands.mk_wand(
                &wand_data,
                args,
                None,
                None,
                WandPledges::Own,
                self.vcx,
                self.deps,
            ) else {
                continue;
            };
            let rhs = wand_data
                .rhs
                .iter()
                .map(|g| {
                    let resources = self.wands.encode_predicates_for_function_shape_node(
                        self.vcx,
                        self.deps,
                        *g,
                        None,
                        |i| args[i],
                    );
                    (
                        mir::Place::from(g.mir_local()),
                        resources.into_iter().collect(),
                    )
                })
                .collect();
            let mut package_script = self.pcs_package_script(final_borrow_state, rhs, label)?;

            for EncodedPledge {
                expiry_postcondition,
                ..
            } in &wand_data.pledges
            {
                let span = expiry_postcondition.span();
                self.vcx.with_span(span, |vcx| {
                    vcx.handle_error("exhale.failed:assertion.false", move |_| {
                        Some(vec![PrustiError::verification(
                            "pledge in the postcondition might not hold.",
                            span.into(),
                        )])
                    });
                    package_script.push(vcx.mk_exhale_stmt(expiry_postcondition.expr(args)));
                });
            }
            wand_packages.push(
                self.vcx
                    .mk_package_stmt(wand, self.vcx.alloc_slice(&package_script)),
            );
        }
        Ok(wand_packages)
    }
}

type EncodedPledges<'vir> = Vec<EncodedPledge<'vir>>;

/// The pledges a wand carries.
#[derive(Clone, Copy, Debug)]
pub enum WandPledges<'vir> {
    /// The function's own pledges (see `WandData::pledges`).
    Own,
    /// A pledge in place of the function's own, over the arguments and the
    /// result in the callee's generic context and without an expiry
    /// obligation, e.g. that of a call through a trait (see
    /// `trait_fn::stub_pledge`).
    Replaced(Option<EncodedPledge<'vir>>),
}

/// Not tied to a caller or callee context. `indirect_pres`, `indirect_posts`,
/// `wand_posts`, and `package_wands` are identity-substituted and intended for
/// use in the callee's own contract; `call_wands` is for caller use and
/// re-substitutes via a [`WandCallContext`].
#[derive(Clone)]
pub struct WandEncOutput<'vir> {
    /// Information about the corresponding function.
    function_data: FunctionData<'vir>,

    /// The lifetime projections of all arguments to the function.
    inputs: Vec<FunctionShapeInput<Generalized>>,

    /// The lifetime projections of all function outputs (according to the
    /// corresponding [`FunctionShape`]). This *includes* lifetime projections
    /// of nested lifetimes in the function arguments.
    outputs: Vec<FunctionShapeOutput<Generalized>>,

    /// Encoded VIR expressions for the magic wands.
    wands: Vec<WandData<'vir>>,
}

/// Substitution context for instantiating a wand at a call site. When `None`,
/// the wand is encoded using the callee's identity substitution (appropriate
/// when emitting wands inside the function being defined). When `Some`, the
/// wand is re-encoded with the call-site substitutions and the caller's
/// generic parameters, so that placeholders like `Self` or other callee
/// generics are replaced by concrete types from the caller's perspective.
pub type WandCallContext<'vir> = Option<GArgs<'vir>>;

impl<'vir> WandEncOutput<'vir> {
    pub(crate) fn fn_sig(
        &self,
        vcx: &'vir vir::VirCtxt<'vir>,
        call_ctx: WandCallContext<'vir>,
    ) -> ty::FnSig<'vir> {
        match call_ctx {
            // TODO: change pcg's `fn_sig` to take `&[GenericArg]` instead of `GenericArgsRef`
            Some(ctx) => self
                .function_data
                .fn_sig(vcx.tcx(), vcx.tcx().mk_args(ctx.args())),
            None => self.function_data.identity_fn_sig(vcx.tcx()),
        }
    }

    pub(crate) fn g_params(
        &self,
        vcx: &'vir vir::VirCtxt<'vir>,
        call_ctx: WandCallContext<'vir>,
    ) -> GParams<'vir> {
        match call_ctx {
            Some(ctx) => ctx.context(),
            None => GParams::new(
                self.function_data.identity_substs(vcx.tcx()),
                self.function_data.param_env(vcx.tcx()),
            ),
        }
    }

    /// The indirect predicates of the given node, or `None` if its lifetime
    /// projection does not exist.
    fn indirect_predicates_for_function_shape_node(
        &self,
        vcx: &'vir vir::VirCtxt<'vir>,
        deps: &mut TaskEncoderDependencies<'vir, impl TaskEncoder>,
        g: FunctionShapeNode<Generalized>,
        call_ctx: WandCallContext<'vir>,
    ) -> Option<IndirectPredicatesEncOutputRef<'vir>> {
        let arg_ty = g.ty(self.fn_sig(vcx, call_ctx));
        let decomp = RustTyDecomposition::from_ty(arg_ty, self.g_params(vcx, call_ctx));
        let region_proj =
            projection_for_generalized_idx(arg_ty, g.region_idx(), decomp, vcx.tcx())?;
        Some(
            deps.require_dep::<IndirectPredicatesEnc>(region_proj)
                .unwrap(),
        )
    }

    /// The (unreified) predicates associated with the given node, or `None` if
    /// there are no resources associated with it.
    #[allow(clippy::type_complexity)]
    fn predicates_for_function_shape_node(
        &self,
        vcx: &'vir vir::VirCtxt<'vir>,
        deps: &mut TaskEncoderDependencies<'vir, impl TaskEncoder>,
        g: FunctionShapeNode<Generalized>,
        call_ctx: WandCallContext<'vir>,
    ) -> Option<Vec<vir::ExprGenBool<'vir, vir::ExprSnap<'vir>, vir::ExprKind<'vir>>>> {
        let predicates = self
            .indirect_predicates_for_function_shape_node(vcx, deps, g, call_ctx)?
            .applications()
            .collect::<Vec<_>>();
        (!predicates.is_empty()).then_some(predicates)
    }

    fn encode_predicates_for_function_shape_node(
        &self,
        vcx: &'vir vir::VirCtxt<'vir>,
        deps: &mut TaskEncoderDependencies<'vir, impl TaskEncoder>,
        g: impl Into<FunctionShapeNode<Generalized>>,
        call_ctx: WandCallContext<'vir>,
        mut snap: impl FnMut(mir::Local) -> vir::ExprSnap<'vir>,
    ) -> Option<vir::ExprBool<'vir>> {
        use vir::Reify;
        let g = g.into();
        let predicates = self.predicates_for_function_shape_node(vcx, deps, g, call_ctx)?;

        let local = g.mir_local();
        let local_snap = snap(local);
        Some(
            vcx.mk_conj(
                &predicates
                    .iter()
                    .map(|p| p.reify(vcx, local_snap))
                    .collect::<Vec<_>>(),
            ),
        )
    }

    /// The predicates of `nodes`, each given the snapshot `snap` of its local,
    /// in an order in which each is framed by the ones before it (see
    /// `frame_order`): an inner referent may be located through an outer one
    /// that belongs to another of the nodes.
    fn encode_predicates_for_function_shape_nodes(
        &self,
        vcx: &'vir vir::VirCtxt<'vir>,
        deps: &mut TaskEncoderDependencies<'vir, impl TaskEncoder>,
        nodes: impl IntoIterator<Item = impl Into<FunctionShapeNode<Generalized>>>,
        call_ctx: WandCallContext<'vir>,
        mut snap: impl FnMut(mir::Local) -> vir::ExprSnap<'vir>,
    ) -> Vec<vir::ExprBool<'vir>> {
        use vir::Reify;
        let mut predicates = Vec::new();
        for g in nodes {
            let g = g.into();
            let Some(indirect) =
                self.indirect_predicates_for_function_shape_node(vcx, deps, g, call_ctx)
            else {
                continue;
            };
            let local_snap = snap(g.mir_local());
            for predicate in indirect.predicates {
                let application = predicate.application.reify(vcx, local_snap);
                predicates.push((predicate.depth, application));
            }
        }
        frame_order(predicates)
    }

    pub fn indirect_pres<'a, E: TaskEncoder>(
        &'a self,
        vcx: &'vir vir::VirCtxt<'vir>,
        local_defs: &'a MirLocalDefEncOutput<'vir>,
        deps: &'a mut TaskEncoderDependencies<'vir, E>,
    ) -> impl Iterator<Item = vir::ExprBool<'vir>> + 'a {
        self.encode_predicates_for_function_shape_nodes(vcx, deps, self.inputs(), None, |i| {
            local_defs[i].impure_shallow_snap
        })
        .into_iter()
    }

    pub fn indirect_posts<'a, E: TaskEncoder>(
        &'a self,
        vcx: &'vir vir::VirCtxt<'vir>,
        local_defs: &'a MirLocalDefEncOutput<'vir>,
        deps: &'a mut TaskEncoderDependencies<'vir, E>,
    ) -> impl Iterator<Item = vir::ExprBool<'vir>> + 'a {
        // The encoded predicates for the input lifetime projections that are
        // not blocked by any of the result lifetime projections. These will be
        // encoded as part of the postcondition of the function (in contrast,
        // the predicates for the blocked inputs will appear on the right-hand
        // side of a magic wand in the postcondition).
        let blocked_inputs = self.blocked_inputs();
        let unblocked_input_posts = self
            .encode_predicates_for_function_shape_nodes(
                vcx,
                deps,
                self.inputs().filter(|i| !blocked_inputs.contains(i)),
                None,
                |i| vcx.mk_old_expr(local_defs[i].impure_shallow_snap),
            )
            .into_iter();

        unblocked_input_posts.chain(self.indirect_output_posts(vcx, local_defs, deps))
    }

    /// That what the arguments point to, except what the result borrows, has
    /// the value it had before the call, for the method of a function that
    /// cannot change it (a pure function). These read the permissions that
    /// `indirect_pres` and `indirect_posts` give.
    pub fn unchanged_input_posts<'a, E: TaskEncoder>(
        &'a self,
        vcx: &'vir vir::VirCtxt<'vir>,
        local_defs: &'a MirLocalDefEncOutput<'vir>,
        deps: &'a mut TaskEncoderDependencies<'vir, E>,
    ) -> impl Iterator<Item = vir::ExprBool<'vir>> + 'a {
        use vir::Reify;
        self.inputs()
            .filter(|i| !self.blocked_inputs().contains(i))
            .flat_map(|lp| {
                let snap = vcx.mk_old_expr(local_defs[lp.mir_local()].impure_shallow_snap);
                self.indirect_predicates_for_function_shape_node(vcx, deps, lp.into(), None)
                    .into_iter()
                    .flat_map(|indirect| indirect.predicates)
                    .map(move |predicate| predicate.unchanged.reify(vcx, (snap, None)))
            })
            .collect::<Vec<_>>()
            .into_iter()
    }

    /// The part of `indirect_posts` for what the result points to.
    pub fn indirect_output_posts<'a, E: TaskEncoder>(
        &'a self,
        vcx: &'vir vir::VirCtxt<'vir>,
        local_defs: &'a MirLocalDefEncOutput<'vir>,
        deps: &'a mut TaskEncoderDependencies<'vir, E>,
    ) -> impl Iterator<Item = vir::ExprBool<'vir>> + 'a {
        self.encode_predicates_for_function_shape_nodes(vcx, deps, self.outputs(), None, |i| {
            local_defs[i].impure_shallow_snap
        })
        .into_iter()
    }

    /// The wands of the function's contract, carrying `pledges`.
    pub fn wand_posts<'a, E: TaskEncoder>(
        &'a self,
        vcx: &'vir vir::VirCtxt<'vir>,
        local_defs: &'a MirLocalDefEncOutput<'vir>,
        pledges: WandPledges<'vir>,
        deps: &'a mut TaskEncoderDependencies<'vir, E>,
    ) -> impl Iterator<Item = vir::ExprBool<'vir>> + 'a {
        let wand_result =
            vcx.mk_local_decl("wand_result", local_defs[mir::RETURN_PLACE].local_snap.ty());
        let wand_result_expr = vcx.mk_local_ex(wand_result);
        let args = local_defs
            .args()
            .map(|arg| vcx.mk_old_expr(arg.impure_snap));
        let args = PledgeExpr::pledge_args(wand_result_expr, args);

        // TODO: wands for late-bound regions
        self.viper_wands().into_iter().filter_map(move |wand_data| {
            let wand = self.mk_wand(&wand_data, args, None, None, pledges, vcx, deps)?;
            Some(vcx.mk_let_expr(
                wand_result,
                local_defs[mir::RETURN_PLACE].impure_snap,
                vcx.mk_wand_expr(wand),
            ))
        })
    }

    /// The wands of a call, carrying `pledges` (as the callee's contract
    /// does, see `MethodCallEncOutput::wand_pledges`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn call_wands<E: TaskEncoder>(
        &self,
        arguments: &[vir::ExprSnap<'vir>],
        (label_pre, label_post): (&'vir str, &'vir str),
        call_ctx: GArgs<'vir>,
        pledges: WandPledges<'vir>,
        visitor: &mut ImpureEncVisitor<'vir, '_, E>,
        blocks_input: impl Fn(WandRhsKey) -> bool,
    ) -> Vec<vir::Wand<'vir>> {
        let result = visitor
            .vcx
            .mk_local_labelled_old_expr(arguments[mir::RETURN_PLACE.as_usize()], label_post);
        let args = (1..arguments.len()).map(|l| {
            visitor
                .vcx
                .mk_local_labelled_old_expr(arguments[l], label_pre)
        });
        let args = PledgeExpr::pledge_args(result, args);
        let mut wands = Vec::new();
        for wand_data in &self.wands {
            if !wand_data.rhs.iter().copied().any(&blocks_input) {
                continue;
            }
            let Some(wand) = self.mk_wand(
                wand_data,
                args,
                Some(label_pre),
                Some(call_ctx),
                pledges,
                visitor.vcx,
                visitor.deps,
            ) else {
                continue;
            };
            wands.push(wand);
        }
        wands
    }

    /// The wand of `wand_data`, carrying `pledges`.
    #[allow(clippy::too_many_arguments)]
    fn mk_wand<E: TaskEncoder>(
        &self,
        wand_data: &WandData<'vir>,
        pledge_args: SpecArgs<'vir>,
        pledge_old_label: Option<&'vir str>,
        call_ctx: WandCallContext<'vir>,
        pledges: WandPledges<'vir>,
        vcx: &'vir vir::VirCtxt<'vir>,
        deps: &mut TaskEncoderDependencies<'vir, E>,
    ) -> Option<vir::Wand<'vir>> {
        debug_assert!(!wand_data.lhs.is_empty());
        let generics = self.generics_subst(call_ctx, vcx, deps);
        let pledge_expr = |pledge: &PledgeExpr<'vir>, pledge_args| match pledge_old_label {
            Some(label) => {
                vcx.with_local_subst(generics, || pledge.expr_at_label(pledge_args, label))
            }
            None => pledge.expr(pledge_args),
        };
        let rhs = self.encode_predicates_for_function_shape_nodes(
            vcx,
            deps,
            wand_data.rhs.iter().copied(),
            call_ctx,
            |i| pledge_args[i],
        );
        let (pledges, pledge_args) = match &pledges {
            WandPledges::Own => (wand_data.pledges.as_slice(), pledge_args),
            WandPledges::Replaced(pledge) => {
                let pledge_args = match (pledge, call_ctx) {
                    (Some(_), Some(call_args)) => {
                        self.cast_to_callee_ctx(pledge_args, call_args, deps)
                    }
                    _ => pledge_args,
                };
                (pledge.as_slice(), pledge_args)
            }
        };
        let rhs = rhs
            .into_iter()
            .chain(
                pledges
                    .iter()
                    .map(|pledge| pledge_expr(&pledge.expiry_postcondition, pledge_args)),
            )
            .collect::<Vec<_>>();
        if rhs.is_empty() {
            // We skip emitting the wand when there is nothing on the RHS, i.e.,
            // nothing would be unblocked by applying this wand, nor are there
            // any pledge postconditions.
            return None;
        }
        let rhs = vcx.mk_conj(&rhs);
        let lhs = self.encode_predicates_for_function_shape_nodes(
            vcx,
            deps,
            wand_data.lhs.iter().copied(),
            call_ctx,
            |i| pledge_args[i],
        );
        let lhs = lhs
            .into_iter()
            .chain(pledges.iter().filter_map(|pledge| {
                let obligation = pledge.expiry_obligation.as_ref()?;
                Some(pledge_expr(obligation, pledge_args))
            }))
            .collect::<Vec<_>>();
        let lhs = vcx.mk_conj(&lhs);
        Some(vcx.mk_wand(lhs, rhs))
    }

    /// `pledge_args`, given at a call with `call_args`, cast to the callee's
    /// generic context.
    fn cast_to_callee_ctx<E: TaskEncoder>(
        &self,
        pledge_args: SpecArgs<'vir>,
        call_args: GArgs<'vir>,
        deps: &mut TaskEncoderDependencies<'vir, E>,
    ) -> SpecArgs<'vir> {
        // As in `generics_subst`, a wand has no way to report an encoding
        // error.
        let (inputs, output) = RustSignature::new(self.function_data.def_id())
            .casters(call_args, deps)
            .unwrap();
        let args = inputs.iter().enumerate().map(|(idx, caster)| {
            caster.cast_to_callee_ctx(pledge_args[mir::Local::from_usize(idx + 1)])
        });
        let result = output.cast_to_callee_ctx(pledge_args[mir::RETURN_PLACE]);
        PledgeExpr::pledge_args(result, args.collect::<Vec<_>>())
    }

    /// The pledges are encoded once, at the callee's identity substitution,
    /// so they refer to the callee's generic parameters. At a call site, these
    /// are replaced by the call's generic arguments, as Viper does for the
    /// callee's postcondition (from which the caller holds the wand).
    fn generics_subst<E: TaskEncoder>(
        &self,
        call_ctx: WandCallContext<'vir>,
        vcx: &'vir vir::VirCtxt<'vir>,
        deps: &mut TaskEncoderDependencies<'vir, E>,
    ) -> &'vir FxHashMap<&'vir str, vir::ExprDyn<'vir>> {
        let Some(call_args) = call_ctx else {
            return vcx.alloc(FxHashMap::default());
        };
        let params = deps
            .require_dep::<GenericParamsEnc>(self.g_params(vcx, None))
            .unwrap();
        let args = deps.require_dep::<GArgsTyEnc>(call_args).unwrap();
        let tys = params
            .ty_decls()
            .iter()
            .zip(args.get_ty::<(), !>())
            .map(|(decl, arg)| (decl.name, arg.as_dyn()));
        let consts = params
            .const_decls()
            .iter()
            .zip(args.get_const::<(), !>())
            .map(|(decl, arg)| (decl.name, arg.as_dyn()));
        vcx.alloc(tys.chain(consts).collect())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct WandEncTask<'tcx> {
    pub data: FunctionData<'tcx>,
}

impl<'tcx> WandEncTask<'tcx> {
    pub fn def_id(&self) -> DefId {
        self.data.def_id()
    }

    pub fn function_shape(
        &self,
        vcx: &vir::VirCtxt<'tcx>,
    ) -> Result<FunctionShape<Generalized>, MakeFunctionShapeError> {
        self.data.shape(vcx.tcx())
    }
}

pub type WandRhsKey = FunctionShapeInput<Generalized>;
pub type WandLhsKey = FunctionShapeNode<Generalized>;

#[derive(Clone, Debug)]
pub struct WandData<'vir> {
    /// Lifetime projections on the right-hand side of the wand. Guaranteed to be
    /// non-empty.
    rhs: Vec<WandRhsKey>,
    /// Lifetime projections on the left-hand side of the wand. Guaranteed to be
    /// non-empty.
    lhs: Vec<WandLhsKey>,
    pledges: EncodedPledges<'vir>,
}

impl<'vir> WandData<'vir> {
    pub fn new(lhs: Vec<WandLhsKey>, rhs: Vec<WandRhsKey>, pledges: EncodedPledges<'vir>) -> Self {
        debug_assert!(!lhs.is_empty());
        debug_assert!(!rhs.is_empty());
        Self { rhs, lhs, pledges }
    }

    /// The lifetime projections of the arguments that the wand gives back.
    pub fn given_back(&self) -> impl Iterator<Item = WandRhsKey> + '_ {
        self.rhs.iter().copied()
    }
}

impl TaskEncoder for WandEnc {
    task_encoder::encoder_cache!(WandEnc);

    type TaskDescription<'vir> = WandEncTask<'vir>;

    type TaskKey<'vir> = WandEncTask<'vir>;

    type OutputFullDependency<'vir> = WandEncOutput<'vir>;

    const ENCODER_NAME: &'static str = "wand encoder";

    fn task_to_key<'vir>(task: &Self::TaskDescription<'vir>) -> Self::TaskKey<'vir> {
        task.clone()
    }

    fn do_encode_full<'vir>(
        task_key: &Self::TaskKey<'vir>,
        deps: &mut TaskEncoderDependencies<'vir, Self>,
    ) -> EncodeFullResult<'vir, Self> {
        deps.emit_output_ref(task_key.clone(), ())?;
        vir::with_vcx(|vcx| {
            let def_id = task_key.def_id();

            let shape = task_key.function_shape(vcx).map_err(|e| {
                EncodeFullError::unsupported(format!("function shape: {e:?}"), Vec::new())
            })?;

            let coupled_edges = shape.coupled_edges();
            let edges: FxHashSet<_> = shape.edges().map(|e| (e.input(), e.output())).collect();

            let (inputs, outputs) = shape.take_inputs_and_outputs();
            let spec = deps.require_dep::<MirSpecEnc>((def_id, def_id, MirSpecEncMode::Impure))?;
            if coupled_edges.is_empty() {
                assert!(spec.pledges.is_empty());
                return Ok((
                    (),
                    WandEncOutput {
                        function_data: task_key.data,
                        inputs,
                        outputs,
                        wands: vec![],
                    },
                ));
            }
            let pledges = spec.pledges;
            let wands: Vec<WandData<'vir>> = coupled_edges
                .into_iter()
                .filter_map(|hyper_edge| {
                    let (sources, mut targets) = hyper_edge.into_tuple();
                    // We don't want to emit an identity wand, like P --* P. This can happen when
                    // PCG returns self-edges, like for fn(x: &'a mut &'b i32) where 'b is in
                    // invariant position and we therefore have an edge x|'b -> x|'b.
                    // Currently, these edges also prevent us from emitting indirect postconditions.
                    // TODO: we might want to emit these identity wands in the future to attach functional
                    // specifications to them. We still need to emit the resources on the wand's LHS.
                    let mut sources_as_nodes = sources
                        .iter()
                        .map(|&s| s.to_function_shape_node())
                        .collect::<Vec<_>>();
                    sources_as_nodes.sort();
                    targets.sort();
                    if sources_as_nodes == targets {
                        return None;
                    }
                    Some(WandData::new(targets, sources, pledges.clone()))
                })
                .collect();
            let mut output: WandEncOutput<'vir> = WandEncOutput {
                function_data: task_key.data,
                inputs,
                outputs,
                wands: Vec::new(),
            };
            output.wands = output
                .select_wands(wands, !pledges.is_empty(), &edges, vcx, deps)
                .map_err(|message| EncodeFullError::unsupported(message, Vec::new()))?;
            Ok(((), output))
        })
    }
}

impl<'vir> WandEncOutput<'vir> {
    /// Selects the wands to emit among those of the coupled edges, rejecting
    /// the shapes that cannot be encoded precisely. Pledges that cannot be
    /// attached to one wand are reported and left out.
    fn select_wands<E: TaskEncoder>(
        &self,
        wands: Vec<WandData<'vir>>,
        has_pledges: bool,
        edges: &FxHashSet<(WandRhsKey, WandLhsKey)>,
        vcx: &'vir vir::VirCtxt<'vir>,
        deps: &mut TaskEncoderDependencies<'vir, E>,
    ) -> Result<Vec<WandData<'vir>>, String> {
        let mut has_resources = |g: FunctionShapeNode<Generalized>| {
            self.predicates_for_function_shape_node(vcx, deps, g, None)
                .is_some()
        };
        // A wand is only needed if it gives back a resource, or to carry the
        // pledges if none does (e.g. for shared references).
        let (mut wands, resourceless): (Vec<_>, Vec<_>) = wands
            .into_iter()
            .partition(|wand_data| wand_data.rhs.iter().any(|g| has_resources((*g).into())));
        // A wand gives back its sources only once all of its targets have
        // expired. That matches the signature only if each source with
        // resources flows into each target with resources.
        for wand_data in &mut wands {
            // The call can expire a resourceless source before the sources
            // for which the wand returns permissions.
            wand_data.rhs.retain(|g| has_resources((*g).into()));
            let targets = wand_data
                .lhs
                .iter()
                .filter(|g| has_resources(**g))
                .collect::<Vec<_>>();
            let precise = wand_data.rhs.iter().all(|source| {
                let mut targets = targets.iter();
                targets.all(|target| edges.contains(&(*source, **target)))
            });
            if !precise {
                return Err(
                    "borrows in the result that expire separately but depend on a common \
                     argument are not supported"
                        .to_string(),
                );
            }
        }
        if has_pledges {
            if wands.is_empty() {
                wands.extend(resourceless.into_iter().take(1));
            } else if wands.len() > 1 {
                // It is unclear which expiry the pledges refer to. They are
                // left out, each with its expiry obligation: then neither the
                // function nor its callers rely on any of them, so both are
                // still encoded. The encoding goes on, so the proof that the
                // error was reported is not needed.
                let span = wands[0].pledges[0].expiry_postcondition.span();
                let _ = vcx.emit_early_error(
                    PrustiError::unsupported(
                        "pledges on a function whose result contains borrows that expire \
                         separately are not supported",
                        span.into(),
                    )
                    .add_note("the pledges of the function are skipped", None),
                );
                for wand in &mut wands {
                    wand.pledges.clear();
                }
            }
        }
        Ok(wands)
    }

    pub fn viper_wands(&self) -> Vec<WandData<'vir>> {
        self.wands.clone()
    }

    /// All lifetime projections in the arguments that are blocked by any of the
    /// lifetime projections in the function's result.
    pub fn blocked_inputs(&self) -> FxHashSet<FunctionShapeInput<Generalized>> {
        self.wands
            .iter()
            .flat_map(|wand| wand.rhs.iter().copied())
            .collect()
    }

    /// The lifetimes of `inputs`, each with its argument, as they appear in
    /// the identity signature (see `fn_sig`).
    pub fn input_lifetimes(
        &self,
        vcx: &'vir vir::VirCtxt<'vir>,
        inputs: impl IntoIterator<Item = FunctionShapeInput<Generalized>>,
    ) -> FxHashSet<(mir::Local, GeneralizedLifetime<'vir>)> {
        let sig = self.fn_sig(vcx, None);
        inputs
            .into_iter()
            .map(|input| {
                let ty = FunctionShapeNode::from(input).ty(sig);
                let lifetimes: IndexVec<_, GeneralizedLifetime<'vir>> =
                    vcx.tcx().extract_regions(ty);
                (input.mir_local(), lifetimes[input.region_idx()])
            })
            .collect()
    }

    pub fn inputs(&self) -> impl Iterator<Item = FunctionShapeInput<Generalized>> + '_ {
        self.inputs.iter().copied()
    }

    pub fn outputs(&self) -> impl Iterator<Item = FunctionShapeOutput<Generalized>> + '_ {
        self.outputs.iter().copied()
    }
}
