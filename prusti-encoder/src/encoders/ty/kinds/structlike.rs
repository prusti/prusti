use crate::encoders::{
    TyUseImpureEnc,
    ty::{
        RustTyDatas,
        data::{StructData, TyData},
        impure::{
            ImpureTyDatas, PredicateBuilder, TyImpureEnc, TyImpureFieldData, TyImpureStructData,
        },
        pure::{
            AdtBuilder, PureTyDatas, SnapDepth, TyPureEnc, TyPureFieldData, TyPureFieldRef,
            TyPureStructData,
        },
        rust_ty::{RustFieldAddress, RustTySpecial},
        use_pure::TyUsePureEnc,
    },
};
use task_encoder::{EncodeFullError, TaskEncoderDependencies};
use vir::{CastType, HasType, PredicateIdn};

pub(crate) fn ty_pure<'vir>(
    task_key: &TyData<'vir, RustTyDatas>,
    data: &StructData<'vir, RustTyDatas>,
    deps: &mut TaskEncoderDependencies<'vir, TyPureEnc>,
    builder: &mut AdtBuilder<'vir>,
) -> Result<StructData<'vir, PureTyDatas>, EncodeFullError<'vir, TyPureEnc>> {
    let data = ty_pure_variant("", None, task_key, data, deps, builder)?;
    if builder.has_deep_snapshot() {
        builder.define_to_shallow(|_, snap| Some(variant_to_shallow(&data, snap)));
    }
    Ok(data)
}

/// The shallow snapshot of the deep snapshot `snap` of the variant `data`:
/// the shallow snapshots of its fields.
pub(super) fn variant_to_shallow<'vir>(
    data: &StructData<'vir, PureTyDatas>,
    snap: vir::ExprCSnap<'vir>,
) -> vir::ExprCSnap<'vir> {
    let fields = data
        .fields
        .iter()
        .map(|field| {
            let value = field.read.get(SnapDepth::Deep).call()(snap);
            match field.to_shallow {
                Some(to_shallow) => to_shallow.call()(value.downcast_ty()).upcast_ty(),
                None => value,
            }
        })
        .collect::<Vec<_>>();
    data.data.field_snaps_to_snap.get(SnapDepth::Shallow).call()(&fields)
}

pub(super) fn ty_pure_variant<'vir>(
    prefix: &str,
    discr: Option<vir::ExprCSnap<'vir>>,
    task_key: &TyData<'vir, RustTyDatas>,
    data: &StructData<'vir, RustTyDatas>,
    deps: &mut TaskEncoderDependencies<'vir, TyPureEnc>,
    builder: &mut AdtBuilder<'vir>,
) -> Result<StructData<'vir, PureTyDatas>, EncodeFullError<'vir, TyPureEnc>> {
    let field_refs = data
        .fields
        .iter()
        .map(|f| deps.require_ref::<TyUsePureEnc>(f.decompose(task_key.params)))
        .collect::<Result<Vec<_>, _>>()?;
    // Only the deep snapshot holds the deep snapshots of the fields.
    let shallow_field_tys = builder.vcx.alloc_slice(
        &field_refs
            .iter()
            .map(|f| f.shallow_snapshot)
            .collect::<Vec<_>>(),
    );
    let (field_snaps_to_snap, des, field_snaps_to_shallow_snap, shallow_des) = if builder
        .has_deep_snapshot()
    {
        let deep_field_tys = builder
            .vcx
            .alloc_slice(&field_refs.iter().map(|f| f.snapshot).collect::<Vec<_>>());
        let (deep, des) = builder.constructor(prefix, deep_field_tys, discr);
        let (shallow, shallow_des) = builder.shallow_constructor(prefix, shallow_field_tys, discr);
        (deep, des, Some(shallow), Some(shallow_des))
    } else {
        let (cons, des) = builder.constructor(prefix, shallow_field_tys, discr);
        (cons, des, None, None)
    };

    // For a `Box`, its extras and the address of its (dynamic) value field.
    let box_data = if let RustTySpecial::Box = task_key.special {
        Some(super::r#box::mk_pure_box_data(
            task_key, data, deps, builder,
        )?)
    } else {
        None
    };

    let ref_self_decl = builder.vcx.mk_local_decl("self", vir::TYPE_REF);
    let ref_self = builder.vcx.mk_local_ex(ref_self_decl);
    let params = builder.params.clone();

    assert_eq!(des.len(), data.fields.len());
    let des = des
        .iter()
        .zip(&data.fields)
        .enumerate()
        .map(|(idx, (read, field))| {
            let ref_to_field_ref = match field.address {
                RustFieldAddress::Constant => {
                    let args = (ref_self_decl.ty(), params.ty_args(), params.const_args());
                    let params = (ref_self_decl, params.ty_decls(), params.const_decls());
                    TyPureFieldRef::Constant(builder.function(
                        &format!("{prefix}field_{idx}"),
                        args,
                        vir::TYPE_REF,
                        params,
                        &[],
                        &[vir::expr! { ((ref_self) == (null)) == ((result: Ref) == (null)) }],
                        None,
                    ))
                }
                RustFieldAddress::Dynamic => TyPureFieldRef::Dynamic(box_data.unwrap().1),
            };
            TyPureFieldData {
                read: builder.by_snap_depth(
                    read.downcast_ty(),
                    shallow_des.as_ref().map(|des| des[idx].downcast_ty()),
                ),
                shallow_ty: field_refs[idx].shallow_snapshot,
                to_shallow: field_refs[idx].to_shallow,
                ref_to_field_ref,
            }
        })
        .collect::<Vec<_>>();
    Ok(StructData::new(
        TyPureStructData {
            field_snaps_to_snap: builder
                .by_snap_depth(field_snaps_to_snap, field_snaps_to_shallow_snap),
            box_data: box_data.map(|(box_data, _)| box_data),
        },
        des,
    ))
}

pub(crate) fn ty_impure<'vir>(
    task_key: &TyData<'vir, (RustTyDatas, PureTyDatas)>,
    data: &StructData<'vir, (RustTyDatas, PureTyDatas)>,
    deps: &mut TaskEncoderDependencies<'vir, TyImpureEnc>,
    builder: &mut PredicateBuilder<'vir>,
) -> Result<StructData<'vir, ImpureTyDatas>, EncodeFullError<'vir, TyImpureEnc>> {
    let (data, _, snap_expr_deep, snap_expr_shallow) =
        ty_impure_variant("", task_key, data, deps, builder)?;

    // Ref-to-snap
    let deep_pres = builder.indirect_deep_pres(deps)?;
    builder.mk_deep_snap_function(Some(snap_expr_deep), &deep_pres, &[]);
    builder.mk_shallow_snap_function(Some(snap_expr_shallow), &[]);
    Ok(data)
}

pub(super) type ImpureVariant<'vir> = (
    StructData<'vir, ImpureTyDatas>,
    PredicateIdn<'vir, (vir::Ref, vir::ManyTyVal, vir::ManyCSnap)>,
    vir::ExprCSnap<'vir>,
    vir::ExprCSnap<'vir>,
);

pub(crate) fn ty_impure_variant<'vir>(
    prefix: &str,
    task_key: &TyData<'vir, (RustTyDatas, PureTyDatas)>,
    data: &StructData<'vir, (RustTyDatas, PureTyDatas)>,
    deps: &mut TaskEncoderDependencies<'vir, TyImpureEnc>,
    builder: &mut PredicateBuilder<'vir>,
) -> Result<ImpureVariant<'vir>, EncodeFullError<'vir, TyImpureEnc>> {
    let fields = data
        .fields
        .iter()
        .map(|f| {
            let ty = f.0.decompose(task_key.0.params);
            deps.require_dep::<TyUseImpureEnc>(ty)
        })
        .collect::<Result<Vec<_>, _>>()?;

    let ref_self_decl = builder.ref_self_decl();
    let ref_self = builder.vcx.mk_local_ex(ref_self_decl);

    // For a `Box`, its extras and the (heap-dependent) address of its dynamic
    // value field. Since the value field comes after the `Unique` field, its
    // predicate conjunct below is framed.
    let box_data = if let RustTySpecial::Box = task_key.0.special {
        Some(super::r#box::mk_impure_box_data(data, &fields, builder))
    } else {
        None
    };

    // Ref-to-Ref function for every field
    let field_accessors = data
        .fields
        .iter()
        .map(|field| TyImpureFieldData {
            ref_to_field_ref: match field.1.ref_to_field_ref {
                TyPureFieldRef::Constant(ref_to_field_ref) => ref_to_field_ref,
                TyPureFieldRef::Dynamic(_) => box_data.unwrap().1,
            },
        })
        .collect::<Vec<_>>();

    // main variant predicate
    let mut pred_name = String::new();
    if !prefix.is_empty() {
        pred_name = format!("{prefix}owned");
    }
    let pred_expr = builder.vcx.mk_conj(
        &fields
            .iter()
            .zip(&field_accessors)
            .map(|(field, TyImpureFieldData { ref_to_field_ref })| {
                field.ref_to_pred(
                    builder.vcx,
                    ref_to_field_ref(
                        ref_self,
                        builder.params.ty_exprs(),
                        builder.params.const_exprs(),
                    ),
                    None,
                )
            })
            .collect::<Vec<_>>(),
    );
    let pred_owned = builder.mk_predicate(&pred_name, Some(pred_expr));

    // Ref-to-snap
    let shallow_snap_args: Vec<&'vir vir::ExprGenData<'vir, (), !, vir::Snap>> = fields
        .iter()
        .zip(&field_accessors)
        .map(|(field, TyImpureFieldData { ref_to_field_ref })| {
            field.ref_to_shallow_snap(ref_to_field_ref(
                ref_self,
                builder.params.ty_exprs(),
                builder.params.const_exprs(),
            ))
        })
        .collect::<Vec<_>>();
    let shallow_variant_snap_expr =
        data.1.field_snaps_to_snap.get(SnapDepth::Shallow).call()(shallow_snap_args.as_slice());

    let deep_variant_snap_expr = if task_key.0.has_deep_snapshot {
        let deep_snap_args: Vec<&'vir vir::ExprGenData<'vir, (), !, vir::Snap>> = fields
            .iter()
            .zip(&field_accessors)
            .map(|(field, TyImpureFieldData { ref_to_field_ref })| {
                field.ref_to_deep_snap(ref_to_field_ref(
                    ref_self,
                    builder.params.ty_exprs(),
                    builder.params.const_exprs(),
                ))
            })
            .collect::<Vec<_>>();
        data.1.field_snaps_to_snap.get(SnapDepth::Deep).call()(deep_snap_args.as_slice())
    } else {
        shallow_variant_snap_expr
    };

    Ok((
        StructData::new(
            TyImpureStructData {
                box_data: box_data.map(|(box_data, _)| box_data),
            },
            field_accessors,
        ),
        pred_owned,
        deep_variant_snap_expr,
        shallow_variant_snap_expr,
    ))
}
