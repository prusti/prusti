use std::cell::RefCell;

use prusti_interface::specs::{
    specifications::SpecQuery,
    typed::{self, DefSpecificationMap, Pledge, ProcedureSpecification, SpecificationItem},
};
use prusti_rustc_interface::{middle::ty, span::def_id::DefId};
use task_encoder::{EncodeFullResult, TaskEncoder, TaskEncoderDependencies};

use crate::encoders::ty::generics::GArgs;

pub struct SpecEnc;

pub type SpecEncError = ();

#[derive(Clone, Debug)]
pub struct SpecEncOutput<'vir> {
    pub pres: SpecificationItem<&'vir [DefId]>,
    pub posts: SpecificationItem<&'vir [DefId]>,
    pub pledges: SpecificationItem<&'vir [Pledge]>,
}

thread_local! {
    static DEF_SPEC_MAP: RefCell<Option<DefSpecificationMap>> = RefCell::new(Default::default());
}

pub fn with_type_spec<F, R>(f: F) -> R
where
    F: FnOnce(&DefSpecificationMap) -> R,
{
    vir::with_vcx(|vcx| f(vcx.specs.as_ref().unwrap().borrow().get_type_specs()))
}

pub fn with_proc_spec<'tcx, F, R>(query: SpecQuery<'tcx>, f: F) -> Option<R>
where
    F: FnOnce(&ProcedureSpecification) -> R,
{
    vir::with_vcx(|vcx| {
        let specs = vcx.specs.as_ref().unwrap();
        specs
            .borrow_mut()
            .get_and_refine_proc_spec(vcx.tcx(), query)
            .map(f)
    })
}

/// Whether a function's spec is trusted -- assumed rather than verified. This
/// holds if the function itself is marked `#[trusted]` (never inherited; see
/// `ProcedureSpecification::refine`), or if the spec derives from an
/// `#[extern_spec]` and the function is foreign: such specs are always
/// assumed (the mandatory `#[trusted]` inside the extern spec covers them).
/// In particular a foreign impl inheriting the spec of an extern-spec'd trait
/// method is assumed, necessarily: the annotation postdates the compilation
/// of the defining crate (or that crate is not compiled by Prusti at all,
/// e.g. `std`), so no body for it can ever have been exported. A *local* impl
/// of such a trait has a body and is verified.
pub fn spec_is_trusted(proc_spec: &ProcedureSpecification, def_id: DefId) -> bool {
    let user_trusted = proc_spec
        .trusted
        .extract_with_selective_replacement()
        .copied()
        .unwrap_or_default();
    let extern_trusted = proc_spec.extern_spec.is_some() && !def_id.is_local();
    user_trusted || extern_trusted
}

pub fn is_function_trusted(def_id: DefId) -> bool {
    let substs = ty::GenericArgs::identity_for_item(vir::with_vcx(|vcx| vcx.tcx()), def_id);
    with_proc_spec(
        SpecQuery::GetProcKind(def_id, substs),
        |proc_spec: &ProcedureSpecification| spec_is_trusted(proc_spec, def_id),
    )
    .unwrap_or_default()
}

pub fn is_function_pure<'tcx>(def_id: DefId, args: GArgs<'tcx>) -> bool {
    with_proc_spec(
        SpecQuery::GetProcKind(def_id, args.args()),
        |proc_spec: &ProcedureSpecification| kind_is_pure(&proc_spec.kind),
    )
    .unwrap_or_default()
}

/// `kind.is_pure()`, treating an invalid trait-to-impl kind refinement as
/// impure. This is a pure query; the refinement error itself is reported to
/// the user separately by [`report_kind_refinement_error`].
pub fn kind_is_pure(kind: &SpecificationItem<typed::ProcedureSpecificationKind>) -> bool {
    kind.is_pure().unwrap_or(false)
}

/// Emit a user error for an invalid trait-to-impl kind refinement (e.g. an
/// `impl` of a `#[pure]` trait method that is not itself `#[pure]`); a no-op if
/// the refinement is valid. Kept separate from the purity query so it can be
/// called once per function, at encoding time, rather than on every query.
pub fn report_kind_refinement_error(
    def_id: DefId,
    kind: &SpecificationItem<typed::ProcedureSpecificationKind>,
) {
    use typed::ProcedureSpecificationKind::*;
    let Err(typed::ProcedureSpecificationKindError::InvalidSpecKindRefinement(base, refined)) =
        kind.is_pure()
    else {
        return;
    };
    vir::with_vcx(|vcx| {
        let name = vcx.tcx().def_path_str(def_id);
        let span = vcx.tcx().def_span(def_id).into();
        let error = match (base, refined) {
            (Pure, Impure) => {
                let mut error = prusti_interface::PrustiError::incorrect(
                    format!("`{name}` implements a `#[pure]` trait method and so must itself be `#[pure]`"),
                    span,
                )
                .set_help("add `#[pure]` to the implementation");
                // Point at the `#[pure]` in the trait definition (its
                // `specs_version` marker is spanned at the annotation), when
                // the trait method is available locally.
                if let Some(trait_item) = vcx
                    .tcx()
                    .opt_associated_item(def_id)
                    .and_then(|item| item.trait_item_def_id())
                    && let Some(pure_span) =
                        prusti_interface::utils::get_prusti_attr_of(vcx.tcx(), trait_item, "pure")
                            .map(|item| item.span)
                {
                    error = error.add_note(
                        "the trait method is declared `#[pure]` here",
                        Some(pure_span),
                    );
                }
                error
            }
            _ => prusti_interface::PrustiError::incorrect(
                format!("the specification of `{name}` is incompatible with the trait declaration"),
                span,
            ),
        };
        vcx.emit_early_error(error);
    });
}

/// Emit an "unsupported" error if `def_id` implements a trait method that has
/// pledges and declares pledges of its own (with `#[refine_trait_spec]`). A
/// call through the trait assumes the trait's pledges for every impl, and an
/// impl's own pledges are not checked against them. (If the trait has none,
/// the impl's pledges are only assumed for calls that resolve to that impl,
/// whose body is verified against them.)
pub fn report_pledge_refinement_error(def_id: DefId, pledges: &SpecificationItem<Vec<Pledge>>) {
    let SpecificationItem::Refined(trait_pledges, refined) = pledges else {
        return;
    };
    let (false, Some(pledge)) = (trait_pledges.is_empty(), refined.first()) else {
        return;
    };
    vir::with_vcx(|vcx| {
        vcx.emit_early_error(prusti_interface::PrustiError::unsupported(
            format!(
                "pledges on `{}`, which refines the specification of a trait method, are not \
                 supported",
                vcx.tcx().def_path_str(def_id)
            ),
            vcx.tcx().def_span(pledge.rhs).into(),
        ));
    });
}

/// Emit an "unsupported" error for each pledge with an expiry obligation
/// (`assert_on_expiry`) that `def_id`, a method of a trait or of a trait impl,
/// declares itself. Every call of a trait method goes through the trait, which
/// does not establish the obligation, so its pledges with one are left out
/// (see `MirSpecEncOutput::pledges_without_obligation`).
pub fn report_trait_pledge_obligation_error(def_id: DefId) {
    vir::with_vcx(|vcx| {
        let tcx = vcx.tcx();
        let pledges = with_proc_spec(
            SpecQuery::GetProcKind(def_id, ty::List::identity_for_item(tcx, def_id)),
            |spec| match &spec.pledges {
                SpecificationItem::Inherent(pledges) | SpecificationItem::Refined(_, pledges) => {
                    pledges.clone()
                }
                SpecificationItem::Empty | SpecificationItem::Inherited(_) => Vec::new(),
            },
        )
        .unwrap_or_default();
        for obligation in pledges.iter().filter_map(|pledge| pledge.lhs) {
            vcx.emit_early_error(prusti_interface::PrustiError::unsupported(
                format!(
                    "expiry obligations (`assert_on_expiry`) on `{}`, a method of a trait or of a \
                     trait impl, are not supported",
                    tcx.def_path_str(def_id)
                ),
                tcx.def_span(obligation).into(),
            ));
        }
    });
}

pub fn is_type_trusted(ty: ty::Ty) -> bool {
    match ty.kind() {
        prusti_rustc_interface::middle::ty::TyKind::Adt(adt_def, _) => with_type_spec(|def_spec| {
            def_spec
                .get_type_spec(&adt_def.did())
                .map(|type_spec| type_spec.trusted.extract_inherit().unwrap_or_default())
                .unwrap_or_default()
        }),
        _ => false,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SpecEncTask {
    pub def_id: DefId, // ID of the function
                       // TODO: substs here?
}

impl TaskEncoder for SpecEnc {
    task_encoder::encoder_cache!(SpecEnc);
    const ENCODER_NAME: &'static str = "spec encoder";

    type TaskDescription<'vir> = SpecEncTask;

    type TaskKey<'vir> = (
        DefId, // ID of the function
    );

    type OutputFullDependency<'vir> = SpecEncOutput<'vir>;

    type EncodingError = SpecEncError;

    fn task_to_key<'vir>(task: &Self::TaskDescription<'vir>) -> Self::TaskKey<'vir> {
        (
            // TODO
            task.def_id,
        )
    }

    fn do_encode_full<'vir>(
        task_key: &Self::TaskKey<'vir>,
        deps: &mut TaskEncoderDependencies<'vir, Self>,
    ) -> EncodeFullResult<'vir, Self> {
        deps.emit_output_ref(*task_key, ())?;
        vir::with_vcx(|vcx| {
            let (pres, posts, pledges) = with_proc_spec(
                SpecQuery::GetProcKind(
                    task_key.0,
                    ty::List::identity_for_item(vcx.tcx(), task_key.0),
                ),
                |specs| {
                    // TODO: handle specs other than `empty_or_inherent`
                    let pres = specs.pres.map(|items| vcx.alloc_slice(items));
                    let posts = specs.posts.map(|items| vcx.alloc_slice(items));
                    let pledges = specs.pledges.map(|items| vcx.alloc_slice(items));
                    (pres, posts, pledges)
                },
            )
            .unwrap_or((
                SpecificationItem::Empty,
                SpecificationItem::Empty,
                SpecificationItem::Empty,
            ));
            Ok((
                (),
                SpecEncOutput {
                    pres,
                    posts,
                    pledges,
                },
            ))
        })
    }
}

/// The items to encode for one kind of specification, and whether they are
/// expressed in the generics of the item they were inherited from rather than
/// those of the item being encoded.
pub fn spec_items<'vir, T>(spec: &SpecificationItem<&'vir [T]>) -> (&'vir [T], bool) {
    match spec {
        SpecificationItem::Empty => (&[], false),
        SpecificationItem::Inherent(items) => (items, false),
        SpecificationItem::Inherited(items) => (items, true),
        SpecificationItem::Refined(_from, to) => {
            // Here we ignore the original specs: to get to this branch, the
            // task key given to `SpecEnc` was the `DefId` of an trait method
            // implementation, which will happen when encoding the definition
            // of that implementation.
            //
            // At callsites, `MethodCallEnc` will direct the call to the stub
            // method, which uses the `DefId` of the trait item for emitting
            // its specifications.
            (to, false)
        }
    }
}
