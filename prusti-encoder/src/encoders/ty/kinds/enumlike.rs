use task_encoder::{EncodeFullError, TaskEncoderDependencies};
use vir::CastType;

use crate::encoders::{
    TyUseImpureEnc,
    ty::{
        RustTyDatas, RustTyDecomposition,
        data::{EnumData, TyData, VariantData},
        impure::{
            ImpureTyDatas, PredicateBuilder, TyImpureEnc, TyImpureEnumData, TyImpureVariantData,
        },
        pure::{AdtBuilder, PureTyDatas, TyPureEnc, TyPureEnumData, TyPureVariantData},
        use_inhabited::TyUseInhabitedEnc,
    },
};

pub(crate) fn ty_pure<'vir>(
    task_key: &TyData<'vir, RustTyDatas>,
    data: &EnumData<'vir, RustTyDatas>,
    deps: &mut TaskEncoderDependencies<'vir, TyPureEnc>,
    builder: &mut AdtBuilder<'vir>,
) -> Result<EnumData<'vir, PureTyDatas>, EncodeFullError<'vir, TyPureEnc>> {
    let discr_ty =
        deps.require_dep::<TyPureEnc>(RustTyDecomposition::from_prim_ty(data.discr).ty)?;
    let discr_prim = discr_ty.expect_primitive();
    let discr_ty = discr_ty.snapshot;

    let variants = data
        .variants
        .iter()
        .map(|variant| {
            let var_idx_num = variant.vid.as_u32();
            let discr =
                discr_prim.prim_to_snap(discr_prim.expr_from_bits(data.discr, variant.discr_val));

            let specifics = super::structlike::ty_pure_variant(
                &format!("{var_idx_num}_"),
                Some(discr),
                task_key,
                &variant.inner,
                deps,
                builder,
            )?;

            Ok(VariantData::new(TyPureVariantData { discr }, specifics))
        })
        .collect::<Result<Vec<_>, _>>()?;

    // discriminant can only have the selected values
    let snap_to_discr_snap = builder.build_discr_fn(discr_ty.downcast_ty());
    let shallow_snap_to_discr_snap = builder
        .has_deep_snapshot()
        .then(|| builder.build_shallow_discr_fn(discr_ty.downcast_ty()));

    // The shallow snapshot of the variant of the deep snapshot.
    if builder.has_deep_snapshot() {
        let vcx = builder.vcx;
        builder.define_to_shallow(|_, snap| {
            let (last, others) = variants.split_last()?;
            let last = super::structlike::variant_to_shallow(&last.inner, snap);
            Some(others.iter().rev().fold(last, |else_, variant| {
                vcx.mk_ternary_expr(
                    vcx.mk_eq_expr(snap_to_discr_snap.call()(snap), variant.data.discr),
                    super::structlike::variant_to_shallow(&variant.inner, snap),
                    else_,
                )
            }))
        });
    }

    Ok(EnumData::new(
        TyPureEnumData {
            discr_ty,
            discr_prim: *discr_prim,
            snap_to_discr_snap: builder
                .by_snap_depth(snap_to_discr_snap, shallow_snap_to_discr_snap),
        },
        variants,
    ))
}

/// The parts of a variant that `ty_impure` builds the enum's predicate and
/// snapshot functions from.
struct ImpureEnumVariant<'vir> {
    /// The deep snapshot of the variant, unfolding its predicate.
    deep_snap: vir::ExprCSnap<'vir>,
    /// The shallow snapshot of the variant, unfolding its predicate.
    shallow_snap: vir::ExprCSnap<'vir>,
    /// The conjunct of the enum's predicate that holds the variant's predicate
    /// if the discriminant selects it.
    pred: vir::ExprBool<'vir>,
    /// The discriminant value that selects the variant.
    discr: vir::ExprCSnap<'vir>,
    data: VariantData<'vir, ImpureTyDatas>,
}

pub(crate) fn ty_impure<'vir>(
    task_key: &TyData<'vir, (RustTyDatas, PureTyDatas)>,
    data: &EnumData<'vir, (RustTyDatas, PureTyDatas)>,
    deps: &mut TaskEncoderDependencies<'vir, TyImpureEnc>,
    builder: &mut PredicateBuilder<'vir>,
) -> Result<EnumData<'vir, ImpureTyDatas>, EncodeFullError<'vir, TyImpureEnc>> {
    let ref_self_decl = builder.ref_self_decl();
    let ref_self = builder.vcx.mk_local_ex(ref_self_decl);

    // first encode the discriminant's type
    let task = RustTyDecomposition::from_prim_ty(data.0.discr);
    let discr_ty_impure = deps.require_dep::<TyUseImpureEnc>(task)?;

    // Ref-to-Ref function for the discriminant field
    let fdisc_func = builder.function(
        "field_discr",
        ref_self_decl.ty,
        vir::TYPE_REF,
        (ref_self_decl,),
        &[],
        &[vir::expr! { ((ref_self) == (null)) == ((result: Ref) == (null)) }],
        None,
    );
    let ref_disc = fdisc_func(ref_self);
    let snap_disc = discr_ty_impure.ref_to_deep_snap(ref_disc).downcast_ty();

    let variants = data
        .variants
        .iter()
        .map(|variant| {
            let var_idx_num = variant.0.vid.as_u32();

            let (inner, variant_pred, deep_variant_snap_expr, shallow_variant_snap_expr) =
                super::structlike::ty_impure_variant(
                &format!("{var_idx_num}_"),
                task_key,
                &variant.inner,
                deps,
                builder,
            )?;
            let variant_inhabited = builder.vcx.mk_conj(
                &variant
                    .inner
                    .fields
                    .iter()
                    .map(|field| {
                        let ty = field.0.ty().decompose(task_key.0.params);
                        Ok(deps
                            .require_ref::<TyUseInhabitedEnc>(ty)?
                            .inhabited())
                    })
                    .collect::<Result<Vec<_>, EncodeFullError<'vir, TyImpureEnc>>>()?,
            );

            let variant_pred_expr = vir::expr! {
                (([snap_disc])
                    == ([variant.1.discr])) ==> (([variant_inhabited])
                        && ([variant_pred](ref_self, [..[builder.params.ty_exprs()]], [..[builder.params.const_exprs()]])))
            };
            let deep_variant_snap_expr = vir::expr! {
                unfolding ([variant_pred](ref_self, [..[builder.params.ty_exprs()]], [..[builder.params.const_exprs()]])) in (deep_variant_snap_expr)
            };
            let shallow_variant_snap_expr = vir::expr! {
                unfolding ([variant_pred](ref_self, [..[builder.params.ty_exprs()]], [..[builder.params.const_exprs()]])) in (shallow_variant_snap_expr)
            };

            Ok(ImpureEnumVariant {
                deep_snap: deep_variant_snap_expr,
                shallow_snap: shallow_variant_snap_expr,
                pred: variant_pred_expr,
                discr: variant.1.discr,
                data: VariantData::new(TyImpureVariantData {
                    predicate: variant_pred,
                }, inner),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;

    // main predicate
    let variant_predicate = discr_ty_impure.ref_to_pred(builder.vcx, ref_disc, None);
    let variant_values = builder.vcx.mk_disj(
        &variants
            .iter()
            .map(|variant| vir::expr! { ([snap_disc]) == ([variant.discr]) })
            .collect::<Vec<_>>(),
    );
    let variant_predicates = builder
        .vcx
        .mk_conj(&variants.iter().map(|v| v.pred).collect::<Vec<_>>());
    builder.mk_predicate(
        "",
        Some(vir::expr! {
            ([variant_predicate])
            && (([variant_values])
            && ([variant_predicates]))
        }),
    );

    // Ref-to-snap
    let base =
        (task_key.1.unreachable_to_snap)(builder.params.ty_exprs(), builder.params.const_exprs())
            .downcast_ty();
    let deep_inner = variants.iter().fold(base, |else_, variant| {
        builder.vcx.mk_ternary_expr(
            vir::expr! { ([snap_disc]) == ([variant.discr]) },
            variant.deep_snap,
            else_,
        )
    });
    let shallow_base = match task_key.1.to_shallow {
        Some(to_shallow) => to_shallow.call()(base),
        None => base,
    };
    let shallow_inner = variants.iter().fold(shallow_base, |else_, variant| {
        builder.vcx.mk_ternary_expr(
            vir::expr! { ([snap_disc]) == ([variant.discr]) },
            variant.shallow_snap,
            else_,
        )
    });
    let deep_pres = builder.indirect_deep_pres(deps)?;
    builder.mk_deep_snap_function(Some(deep_inner), &deep_pres, &[]);
    builder.mk_shallow_snap_function(Some(shallow_inner), &[]);

    Ok(EnumData::new(
        TyImpureEnumData {
            discr: fdisc_func,
            discr_ty: discr_ty_impure,
        },
        variants.into_iter().map(|v| v.data).collect::<Vec<_>>(),
    ))
}
