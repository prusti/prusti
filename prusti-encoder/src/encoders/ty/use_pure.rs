use prusti_rustc_interface::abi;
use task_encoder::{EncodeFullError, EncodeFullResult, TaskEncoder};
use vir::CastType;

use crate::encoders::{
    Pure,
    ty::{
        LazyRustTy, RustTyDatas,
        generics::{GArgs, GArgsCastEnc, GArgsTyEnc, GParams},
    },
};

use super::{
    TyUseEnc, UseTyDatas,
    data::*,
    generics::{GArgCaster, GArgsTy},
    pure::{PureTyDatas, TyPureEnc, TyPureFieldRef, TyPureRef},
    rust_ty::RustTySpecial,
};

pub(super) type UsePureTyDatas = UseTyDatas<Pure>;

type FieldCaster<'vir> = GArgCaster<'vir, Pure>;

impl<'vir> TyDatas<'vir> for UsePureTyDatas {
    type TyData = TyUsePureRef<'vir>;
    type OpaqueData = <PureTyDatas as TyDatas<'vir>>::OpaqueData;
    type ParamData = <PureTyDatas as TyDatas<'vir>>::ParamData;
    type ArrayData = TyUsePureArrayData<'vir>;
    type PrimitiveData = <PureTyDatas as TyDatas<'vir>>::PrimitiveData;
    type ImmRefData = TyUsePureImmRef<'vir>;
    type MutRefData = TyUsePureMutRef<'vir>;
    type RawData = TyUsePureRaw<'vir>;
    type FieldData = TyUsePureField<'vir>;
    type StructData = TyUsePureStructData<'vir>;
    type VariantData = <PureTyDatas as TyDatas<'vir>>::VariantData;
    type EnumData = <PureTyDatas as TyDatas<'vir>>::EnumData;
    type BuiltinData = TyUsePureBuiltinData<'vir>;
}

pub type TyUsePure<'vir> = Ty<'vir, UsePureTyDatas>;
pub type TyUsePureArray<'vir> = ArrayData<'vir, UsePureTyDatas>;
pub type TyUsePureStruct<'vir> = StructData<'vir, UsePureTyDatas>;
pub type TyUsePureEnum<'vir> = EnumData<'vir, UsePureTyDatas>;

/// Use-side data for a `prusti_contracts` builtin. The collection builtins
/// store their elements as generic snapshots (`s_Param`), so their operations
/// cast the elements with the casters here; `Int`/`Real` have no elements.
#[derive(Debug, Clone, Copy)]
pub struct TyUsePureBuiltinData<'vir> {
    pub pure: <PureTyDatas as TyDatas<'vir>>::BuiltinData,
    /// `[elem, NoCast]` for `Set`/`Multiset`/`Seq`, `[key, val]` for `Map`,
    /// and `[NoCast; 2]` for `Int`/`Real`.
    casters: [FieldCaster<'vir>; 2],
}

impl<'vir> TyUsePureBuiltinData<'vir> {
    /// The element caster of a `Set`/`Multiset`/`Seq`.
    pub fn elem_caster(&self) -> &FieldCaster<'vir> {
        assert!(matches!(
            self.pure,
            super::pure::TyPureBuiltinData::Set
                | super::pure::TyPureBuiltinData::Multiset
                | super::pure::TyPureBuiltinData::Seq
        ));
        &self.casters[0]
    }

    pub fn map_key_caster(&self) -> &FieldCaster<'vir> {
        assert!(matches!(self.pure, super::pure::TyPureBuiltinData::Map));
        &self.casters[0]
    }

    pub fn map_val_caster(&self) -> &FieldCaster<'vir> {
        assert!(matches!(self.pure, super::pure::TyPureBuiltinData::Map));
        &self.casters[1]
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TyUsePureRaw<'vir> {
    /// Caster for the pointer-metadata type, converting the generic
    /// `metadata_access` result into the concrete metadata snapshot.
    metadata_caster: FieldCaster<'vir>,
    pure: <PureTyDatas as TyDatas<'vir>>::RawData,
}

#[derive(Debug, Clone, Copy)]
pub struct TyUsePureImmRef<'vir> {
    referent_caster: FieldCaster<'vir>,
    metadata_caster: FieldCaster<'vir>,
    pure: <PureTyDatas as TyDatas<'vir>>::ImmRefData,
}

#[derive(Debug, Clone)]
pub struct TyUsePureMutRef<'vir> {
    referent_caster: FieldCaster<'vir>,
    metadata_caster: FieldCaster<'vir>,
    pure: <PureTyDatas as TyDatas<'vir>>::MutRefData,
}

#[derive(Debug, Clone, Copy)]
pub struct TyUsePureArrayData<'vir> {
    caster: FieldCaster<'vir>,
    #[allow(dead_code)]
    args: GArgsTy<'vir>,
    pure: <PureTyDatas as TyDatas<'vir>>::ArrayData,
}

#[derive(Debug, Clone, Copy)]
pub struct TyUsePureField<'vir> {
    caster: FieldCaster<'vir>,
    #[allow(dead_code)]
    args: GArgsTy<'vir>,
    pure: <PureTyDatas as TyDatas<'vir>>::FieldData,
}

/// Use-side data for the hardcoded extras of a `Box`.
#[derive(Debug, Clone, Copy)]
pub struct TyUsePureBoxData<'vir> {
    metadata_caster: FieldCaster<'vir>,
}

#[derive(Debug, Clone, Copy)]
pub struct TyUsePureStructData<'vir> {
    #[allow(dead_code)]
    args: GArgsTy<'vir>,
    pure: <PureTyDatas as TyDatas<'vir>>::StructData,
    box_data: Option<TyUsePureBoxData<'vir>>,
}

/// Encodes a type into the snapshot representation. Takes an arbitrary Rust
/// `Ty` and provides a wrapper around the results of the `DomainEnc` encoder.
/// This wrapper handles all the generic casts required.
pub type TyUsePureEnc = TyUseEnc<Pure>;

type EncResult<'vir, T> = Result<T, EncodeFullError<'vir, TyUsePureEnc>>;

#[derive(Debug, Clone, Copy)]
pub struct TyUsePureRef<'vir> {
    /// The deep snapshot (see `TyPureRef`).
    pub snapshot: vir::TypeSnap<'vir>,
    pub shallow_snapshot: vir::TypeSnap<'vir>,
    pub to_shallow: Option<vir::FunctionIdn<'vir, vir::CSnap, vir::CSnap>>,
    args: GArgsTy<'vir>,
    ty_pure_ref: TyPureRef<'vir>,
}

impl<'vir> task_encoder::OutputRefAny for TyUsePureRef<'vir> {}

impl TaskEncoder for TyUsePureEnc {
    task_encoder::encoder_cache!(TyUsePureEnc);

    type TaskDescription<'vir> = super::RustTyDecomposition<'vir>;

    type OutputRef<'vir> = TyUsePureRef<'vir>;
    type OutputFullDependency<'vir> = TyUsePure<'vir>;

    type TaskKey<'tcx> = Self::TaskDescription<'tcx>;

    type EncodingError = ();

    const ENCODER_NAME: &'static str = "pure type encoder";

    fn task_to_key<'vir>(task: &Self::TaskDescription<'vir>) -> Self::TaskKey<'vir> {
        *task
    }

    fn do_encode_full<'vir>(
        task_key: &Self::TaskKey<'vir>,
        deps: &mut task_encoder::TaskEncoderDependencies<'vir, Self>,
    ) -> EncodeFullResult<'vir, Self> {
        let ty_pure_ref = deps.require_ref::<TyPureEnc>(task_key.ty)?;
        let args = deps.require_dep::<GArgsTyEnc>(task_key.args)?;
        let inner = TyUsePureRef {
            args,
            snapshot: ty_pure_ref.deep_snapshot,
            shallow_snapshot: ty_pure_ref.shallow_snapshot,
            to_shallow: ty_pure_ref.to_shallow,
            ty_pure_ref,
        };
        deps.emit_output_ref(*task_key, inner)?;

        let ty_pure = deps.require_dep::<TyPureEnc>(task_key.ty)?;
        let ty = task_key.ty.zip(ty_pure);
        let mut walker = TyUsePureWalker::new(deps, task_key.args)?;
        let specifics = walker.encode_ty(ty)?;
        let ty_use_pure = TyData::new(inner, specifics);
        Ok(((), ty_use_pure.alloc()))
    }

    fn emit_outputs<'vir>(program: &mut task_encoder::Program<'vir>) {
        TyPureEnc::emit_outputs(program)
    }
}

struct TyUsePureWalker<'a, 'vir> {
    deps: &'a mut task_encoder::TaskEncoderDependencies<'vir, TyUsePureEnc>,
    args_t: GArgsTy<'vir>,
    args: GArgs<'vir>,
}

impl<'a, 'vir> TyUsePureWalker<'a, 'vir> {
    fn new(
        deps: &'a mut task_encoder::TaskEncoderDependencies<'vir, TyUsePureEnc>,
        args: GArgs<'vir>,
    ) -> EncResult<'vir, Self> {
        let args_t = deps.require_dep::<GArgsTyEnc>(args)?;
        Ok(TyUsePureWalker { deps, args_t, args })
    }

    fn encode_ty(
        &mut self,
        ty: TyData<'vir, (RustTyDatas, PureTyDatas)>,
    ) -> EncResult<'vir, TySpecifics<'vir, UsePureTyDatas>> {
        let specifics = match &ty.specifics {
            TySpecifics::Param(data) => {
                let _: () = *data.1;
                TySpecifics::mk_param(())
            }
            TySpecifics::Opaque(data) => TySpecifics::mk_opaque(*data.1),
            TySpecifics::Raw((data, raw_domain)) => {
                let metadata_caster = self.encode_normalized(data.metadata, ty.0.params)?;
                TySpecifics::mk_raw(TyUsePureRaw {
                    metadata_caster,
                    pure: **raw_domain,
                })
            }
            TySpecifics::Primitive(data) => TySpecifics::mk_primitive(*data.1),
            TySpecifics::ImmRef((data, ref_domain)) => {
                let referent_caster = self.encode_normalized(data.referent, ty.0.params)?;
                let metadata_caster = self.encode_normalized(data.metadata, ty.0.params)?;
                TySpecifics::mk_immref(TyUsePureImmRef {
                    referent_caster,
                    metadata_caster,
                    pure: **ref_domain,
                })
            }
            TySpecifics::MutRef((data, ref_domain)) => {
                let referent_caster = self.encode_normalized(data.referent, ty.0.params)?;
                let metadata_caster = self.encode_normalized(data.metadata, ty.0.params)?;
                TySpecifics::mk_mutref(TyUsePureMutRef {
                    referent_caster,
                    metadata_caster,
                    pure: **ref_domain,
                })
            }
            TySpecifics::ArrayLike(data) => {
                TySpecifics::ArrayLike(self.encode_array(data, ty.0.params)?)
            }
            TySpecifics::StructLike(data) => {
                let box_data = match ty.0.special {
                    RustTySpecial::Box => Some(TyUsePureBoxData {
                        metadata_caster: self
                            .encode_normalized(ty.box_metadata_ty(), ty.0.params)?,
                    }),
                    RustTySpecial::None => None,
                };
                TySpecifics::StructLike(self.encode_structlike(data, ty.0.params, box_data)?)
            }
            TySpecifics::EnumLike(data) => {
                TySpecifics::EnumLike(self.encode_enumlike(data, ty.0.params)?)
            }
            TySpecifics::Builtin(data) => {
                use super::rust_ty::RustBuiltinData;
                let no_cast = GArgCaster::NoCast;
                let casters = match data.0 {
                    RustBuiltinData::Int | RustBuiltinData::Real => [no_cast, no_cast],
                    RustBuiltinData::Set(elem)
                    | RustBuiltinData::Multiset(elem)
                    | RustBuiltinData::Seq(elem) => {
                        [self.encode_normalized(*elem, ty.0.params)?, no_cast]
                    }
                    RustBuiltinData::Map(key, val) => [
                        self.encode_normalized(*key, ty.0.params)?,
                        self.encode_normalized(*val, ty.0.params)?,
                    ],
                };
                TySpecifics::mk_builtin(TyUsePureBuiltinData {
                    pure: *data.1,
                    casters,
                })
            }
        };
        Ok(specifics)
    }

    fn encode_normalized(
        &mut self,
        inner: LazyRustTy<'vir>,
        params: GParams<'vir>,
    ) -> EncResult<'vir, FieldCaster<'vir>> {
        let normalized = inner.decompose_compare_normalize(params, self.args);
        self.deps.require_dep::<GArgsCastEnc<Pure>>(normalized)
    }

    fn encode_array(
        &mut self,
        data: &ArrayData<'vir, (RustTyDatas, PureTyDatas)>,
        params: GParams<'vir>,
    ) -> EncResult<'vir, ArrayData<'vir, UsePureTyDatas>> {
        let caster = self.encode_normalized(*data.0, params)?;
        let slice = data.slice;
        let data = TyUsePureArrayData {
            caster,
            args: self.args_t,
            pure: *data.data.1,
        };
        Ok(ArrayData::new(data, slice))
    }

    fn encode_structlike(
        &mut self,
        data: &StructData<'vir, (RustTyDatas, PureTyDatas)>,
        params: GParams<'vir>,
        box_data: Option<TyUsePureBoxData<'vir>>,
    ) -> EncResult<'vir, StructData<'vir, UsePureTyDatas>> {
        let fields = data
            .fields
            .iter()
            .map(|field| {
                let caster = self.encode_normalized(field.0.ty(), params)?;
                Ok(TyUsePureField {
                    caster,
                    args: self.args_t,
                    pure: *field.1,
                })
            })
            .collect::<EncResult<'vir, Vec<_>>>()?;
        let data = TyUsePureStructData {
            args: self.args_t,
            pure: *data.1,
            box_data,
        };
        Ok(StructData::new(data, fields))
    }

    fn encode_enumlike(
        &mut self,
        data: &EnumData<'vir, (RustTyDatas, PureTyDatas)>,
        params: GParams<'vir>,
    ) -> EncResult<'vir, EnumData<'vir, UsePureTyDatas>> {
        let variants = data
            .variants
            .iter()
            .map(|variant| {
                let structlike = self.encode_structlike(&variant.inner, params, None)?;
                Ok(VariantData::new(*variant.1, structlike))
            })
            .collect::<EncResult<'vir, Vec<_>>>()?;
        Ok(EnumData::new(*data.1, variants))
    }
}

impl<'vir> TyUsePureRef<'vir> {
    pub fn unreachable_to_snap<Curr, Next>(&self) -> vir::ExprGenSnap<'vir, Curr, Next> {
        self.ty_pure_ref.unreachable_to_snap.call()(self.args.get_ty(), self.args.get_const())
    }

    /// Whether `snap` is the shallow snapshot of a type that constructs a
    /// separate deep one, i.e. it lacks the values behind mutable references.
    pub fn is_shallow<Curr, Next>(&self, snap: vir::ExprGenSnap<'vir, Curr, Next>) -> bool {
        self.to_shallow.is_some() && snap.ty() == self.shallow_snapshot
    }
}

/// The shallow snapshot of `snap`, given the conversion and the type of the
/// shallow snapshot (if the type constructs a deep snapshot).
pub(super) fn to_shallow<'vir, Curr, Next>(
    to_shallow: Option<(
        vir::FunctionIdn<'vir, vir::CSnap, vir::CSnap>,
        vir::TypeSnap<'vir>,
    )>,
    snap: vir::ExprGenSnap<'vir, Curr, Next>,
) -> vir::ExprGenSnap<'vir, Curr, Next> {
    match to_shallow {
        Some((to_shallow, shallow_ty)) if snap.ty() != shallow_ty => {
            to_shallow.call()(snap.downcast_ty()).upcast_ty()
        }
        _ => snap,
    }
}

impl<'vir> TyData<'vir, UsePureTyDatas> {
    /// The snapshot of a zero-sized type such as `()`: all values are equal, so
    /// it is built with the regular (zero-field) constructor. Returns `None`
    /// when the type is not a fieldless struct-like, leaving error handling to
    /// the caller.
    pub fn zst_to_snap<Curr, Next>(&self) -> Option<vir::ExprGenCSnap<'vir, Curr, Next>> {
        match &self.specifics {
            TySpecifics::StructLike(data) if data.fields.is_empty() => {
                Some(data.field_snaps_to_snap(Vec::new()))
            }
            _ => None,
        }
    }

    pub fn metadata_access<Curr, Next>(
        &self,
        snap: vir::ExprGenCSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenSnap<'vir, Curr, Next> {
        match &self.specifics {
            TySpecifics::Raw(data) => data.metadata_access(snap),
            TySpecifics::ImmRef(data) => data.metadata_access(snap),
            TySpecifics::MutRef(data) => data.metadata_access(snap),
            // Cannot be reached as per `UnOp::PtrMetadata` description
            _ => unreachable!("metadata_access called on non-ref type"),
        }
    }
}

impl<'vir> TyUsePureImmRef<'vir> {
    pub fn prim_to_snap<Curr, Next>(
        &self,
        ref_: vir::ExprGenRef<'vir, Curr, Next>,
        metadata: vir::ExprGenSnap<'vir, Curr, Next>,
        inner: vir::ExprGenSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenCSnap<'vir, Curr, Next> {
        let metadata = self.metadata_caster.cast_to_callee_ctx(metadata);
        let inner = self.referent_caster.cast_to_callee_ctx(inner);
        self.pure.prim_to_snap.call()(ref_, metadata.downcast_ty(), inner.downcast_ty())
    }

    pub fn addr_access<Curr, Next>(
        &self,
        snap: vir::ExprGenCSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenRef<'vir, Curr, Next> {
        self.pure.deref_access.call()(snap)
    }

    pub fn metadata_access<Curr, Next>(
        &self,
        snap: vir::ExprGenCSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenSnap<'vir, Curr, Next> {
        let metadata = self.pure.metadata_access.call()(snap);
        self.metadata_caster
            .cast_to_caller_ctx(metadata.upcast_ty())
    }

    /// The snapshot with the address replaced by `null`.
    pub fn value_snap_of<Curr, Next>(
        &self,
        snap: vir::ExprGenCSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenCSnap<'vir, Curr, Next> {
        vir::with_vcx(|vcx| {
            self.pure.prim_to_snap.call()(
                vcx.mk_null().lazy(),
                self.pure.metadata_access.call()(snap),
                self.pure.value_access.call()(snap),
            )
        })
    }

    pub fn value_access<Curr, Next>(
        &self,
        snap: vir::ExprGenCSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenSnap<'vir, Curr, Next> {
        let value = self.pure.value_access.call()(snap);
        self.referent_caster.cast_to_caller_ctx(value.upcast_ty())
    }
}

impl<'vir> TyUsePureRaw<'vir> {
    /// Construct the raw-pointer snapshot from an address and (fat) pointer
    /// metadata. The pointee is opaque, so there is no value/referent argument.
    pub fn prim_to_snap<Curr, Next>(
        &self,
        ref_: vir::ExprGenRef<'vir, Curr, Next>,
        metadata: vir::ExprGenSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenCSnap<'vir, Curr, Next> {
        let metadata = self.metadata_caster.cast_to_callee_ctx(metadata);
        self.pure.prim_to_snap.call()(ref_, metadata.downcast_ty())
    }

    pub fn address_access<Curr, Next>(
        &self,
        snap: vir::ExprGenCSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenRef<'vir, Curr, Next> {
        self.pure.address_access.call()(snap)
    }

    pub fn metadata_access<Curr, Next>(
        &self,
        snap: vir::ExprGenCSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenSnap<'vir, Curr, Next> {
        let metadata = self.pure.metadata_access.call()(snap);
        self.metadata_caster
            .cast_to_caller_ctx(metadata.upcast_ty())
    }
}

impl<'vir> TyUsePureMutRef<'vir> {
    pub fn prim_to_snap<Curr, Next>(
        &self,
        ref_: vir::ExprGenRef<'vir, Curr, Next>,
        metadata: vir::ExprGenSnap<'vir, Curr, Next>,
        val: vir::ExprGenSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenCSnap<'vir, Curr, Next> {
        let metadata = self
            .metadata_caster
            .cast_to_callee_ctx(metadata)
            .downcast_ty();
        self.pure.prim_to_deep_snap.call()(ref_, metadata, self.cast_to_callee_ctx(val))
    }

    /// Construct the shallow snapshot (address and metadata only), e.g. for
    /// assigning a new reference.
    pub fn prim_to_shallow_snap<Curr, Next>(
        &self,
        ref_: vir::ExprGenRef<'vir, Curr, Next>,
        metadata: vir::ExprGenSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenCSnap<'vir, Curr, Next> {
        let metadata = self
            .metadata_caster
            .cast_to_callee_ctx(metadata)
            .downcast_ty();
        self.pure.prim_to_shallow_snap.call()(ref_, metadata)
    }

    /// Whether `snap` is the shallow snapshot, without the referent's value.
    pub fn is_shallow<Curr, Next>(&self, snap: vir::ExprGenCSnap<'vir, Curr, Next>) -> bool {
        snap.ty() == self.pure.shallow_ty
    }

    pub fn deref_access<Curr, Next>(
        &self,
        snap: vir::ExprGenCSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenRef<'vir, Curr, Next> {
        if self.is_shallow(snap) {
            self.pure.shallow_snap_fields.0.call()(snap)
        } else {
            self.pure.deep_snap_fields.0.call()(snap)
        }
    }

    pub fn metadata_access<Curr, Next>(
        &self,
        snap: vir::ExprGenCSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenSnap<'vir, Curr, Next> {
        let metadata = if self.is_shallow(snap) {
            self.pure.shallow_snap_fields.1.call()(snap)
        } else {
            self.pure.deep_snap_fields.1.call()(snap)
        };
        self.metadata_caster
            .cast_to_caller_ctx(metadata.upcast_ty())
    }

    /// Function to access the value, only in the deep snapshot.
    #[track_caller]
    pub fn value_access<Curr, Next>(
        &self,
        snap: vir::ExprGenCSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenSnap<'vir, Curr, Next> {
        assert!(!self.is_shallow(snap), "no value in a shallow snapshot");
        self.cast_to_caller_ctx(self.pure.deep_snap_fields.2.call()(snap))
    }

    pub fn cast_to_caller_ctx<Curr, Next>(
        &self,
        inner_snap: vir::ExprGenPSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenSnap<'vir, Curr, Next> {
        self.referent_caster
            .cast_to_caller_ctx(inner_snap.upcast_ty())
    }

    pub fn cast_to_callee_ctx<Curr, Next>(
        &self,
        inner_snap: vir::ExprGenSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenPSnap<'vir, Curr, Next> {
        self.referent_caster
            .cast_to_callee_ctx(inner_snap)
            .downcast_ty()
    }
}

impl<'vir> TyUsePureArray<'vir> {
    pub fn index<Curr, Next>(
        &self,
        snap: vir::ExprGenCSnap<'vir, Curr, Next>,
        index: vir::ExprGenCSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenSnap<'vir, Curr, Next> {
        let res = self.pure.index_access.call()(snap, index);
        self.caster.cast_to_caller_ctx(res.upcast_ty())
    }

    /// The element snapshot at `index` in its generic (`p_Param`) form, i.e.
    /// without applying the element caster. Use when relating two array-likes
    /// that share the same generic element type, where the concrete conversion
    /// would be redundant.
    pub fn index_generic<Curr, Next>(
        &self,
        snap: vir::ExprGenCSnap<'vir, Curr, Next>,
        index: vir::ExprGenCSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenSnap<'vir, Curr, Next> {
        self.pure.index_access.call()(snap, index).upcast_ty()
    }

    /// The array-like with the given elements (`[a, b, c]`).
    pub fn elems_to_snap<Curr, Next>(
        &self,
        elems: &[vir::ExprGenSnap<'vir, Curr, Next>],
    ) -> vir::ExprGenCSnap<'vir, Curr, Next> {
        vir::with_vcx(|vcx| {
            let elems = elems
                .iter()
                .map(|elem| self.caster.cast_to_callee_ctx(*elem).downcast_ty())
                .collect::<Vec<vir::ExprGenPSnap<'vir, Curr, Next>>>();
            let seq = vcx.mk_seq_literal_expr(vcx.alloc_slice(&elems), vir::TYPE_PSNAP);
            self.pure.from_seq.call()(seq)
        })
    }

    /// The array-like with `len` copies of `elem` (`[elem; len]`), where
    /// `seq_repeat` is the collection builtin `prusti_seq_repeat`.
    pub fn repeat_to_snap<Curr, Next>(
        &self,
        elem: vir::ExprGenSnap<'vir, Curr, Next>,
        len: vir::ExprGenInt<'vir, Curr, Next>,
        seq_repeat: vir::FunctionIdn<'vir, (vir::PSnap, vir::Int), vir::Seq>,
    ) -> vir::ExprGenCSnap<'vir, Curr, Next> {
        let elem = self.caster.cast_to_callee_ctx(elem).downcast_ty();
        self.pure.from_seq.call()(seq_repeat.call()(elem, len))
    }

    /// Get the (Ref) address of an index. Identical to the function one would
    /// call in `use_pure`.
    pub fn ref_to_index_ref<Curr, Next>(
        &self,
        self_ref: vir::ExprGenRef<'vir, Curr, Next>,
        index: vir::ExprGenCSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenRef<'vir, Curr, Next> {
        self.data.pure.ref_to_index_ref.call()(self_ref, index, self.args.get_ty())
    }
}

impl<'vir> TyUsePureStruct<'vir> {
    /// The `Unique` field's snapshot of a `Box`, where its pointer lives.
    #[track_caller]
    fn box_unique_snap<Curr, Next>(
        &self,
        snap: vir::ExprGenCSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenCSnap<'vir, Curr, Next> {
        assert!(self.data.box_data.is_some(), "expected box");
        self[abi::FieldIdx::ZERO].read(snap).downcast_ty()
    }

    /// Function to access the address of the boxed `T` (read out of the raw
    /// pointer's snapshot).
    #[track_caller]
    pub fn box_address_access<Curr, Next>(
        &self,
        snap: vir::ExprGenCSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenRef<'vir, Curr, Next> {
        assert!(self.data.box_data.is_some(), "expected box");
        let TyPureFieldRef::Dynamic(address_access) =
            self.fields.last().unwrap().pure.ref_to_field_ref
        else {
            unreachable!()
        };
        address_access.call()(self.box_unique_snap(snap))
    }

    /// Function to access the pointer metadata of a `Box`.
    #[track_caller]
    pub fn box_metadata_access<Curr, Next>(
        &self,
        snap: vir::ExprGenCSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenSnap<'vir, Curr, Next> {
        let box_data = self.data.pure.box_data.expect("expected box");
        let metadata = box_data.metadata_access.call()(self.box_unique_snap(snap));
        self.data
            .box_data
            .expect("expected box")
            .metadata_caster
            .cast_to_caller_ctx(metadata.upcast_ty())
    }

    /// Function to access the value of the boxed `T` (the box's last field).
    #[track_caller]
    pub fn box_value_access<Curr, Next>(
        &self,
        snap: vir::ExprGenCSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenSnap<'vir, Curr, Next> {
        assert!(self.data.box_data.is_some(), "expected box");
        self.fields.last().unwrap().read(snap)
    }

    /// The snapshot of a `Box` (given as `snap`) with the boxed `T` replaced
    /// by `value`.
    #[track_caller]
    pub fn with_box_value<Curr, Next>(
        &self,
        snap: vir::ExprGenCSnap<'vir, Curr, Next>,
        value: vir::ExprGenSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenCSnap<'vir, Curr, Next> {
        assert!(self.data.box_data.is_some(), "expected box");
        self.with_field(
            snap,
            abi::FieldIdx::from_usize(self.fields.len() - 1),
            value,
        )
    }

    /// The snapshot of a `Box` (given as `snap`) with the same address and
    /// other fields, but new pointer metadata and value; used for unsize
    /// coercions. `metadata` and `value` are given in this box's context.
    #[track_caller]
    pub fn box_unsize_snap<Curr, Next>(
        &self,
        snap: vir::ExprGenCSnap<'vir, Curr, Next>,
        metadata: vir::ExprGenSnap<'vir, Curr, Next>,
        value: vir::ExprGenSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenCSnap<'vir, Curr, Next> {
        let box_data = self.data.box_data.expect("expected box");
        // The `Unique` around the same address with the new metadata.
        let metadata = box_data.metadata_caster.cast_to_callee_ctx(metadata);
        let unique = self.data.pure.box_data.unwrap().mk_unique.call()(
            self.box_unique_snap(snap),
            self.box_address_access(snap),
            metadata.downcast_ty(),
        );
        // The box itself: the new `Unique`, the other fields, the new value.
        let mut snaps = vec![unique.upcast_ty()];
        snaps.extend(
            self.fields[1..self.fields.len() - 1]
                .iter()
                .map(|f| f.read(snap)),
        );
        snaps.push(value);
        self.field_snaps_to_snap(snaps)
    }

    /// The snapshot with the given (deep or shallow) snapshots of the fields.
    /// It is the deep snapshot only if all fields have a deep snapshot.
    pub fn field_snaps_to_snap<Curr, Next>(
        &self,
        mut snaps: Vec<vir::ExprGenSnap<'vir, Curr, Next>>,
    ) -> vir::ExprGenCSnap<'vir, Curr, Next> {
        assert_eq!(snaps.len(), self.fields.len());
        for (snap, field) in snaps.iter_mut().zip(&self.fields) {
            *snap = field.caster.cast_to_callee_ctx(*snap);
        }
        let deep = |snaps: &[vir::ExprGenSnap<'vir, Curr, Next>]| {
            snaps.iter().zip(&self.fields).all(|(snap, field)| {
                field.pure.to_shallow.is_none() || snap.ty() != field.pure.shallow_ty
            })
        };
        match self.pure.field_snaps_to_shallow_snap {
            Some(_) if deep(&snaps) => self.pure.field_snaps_to_snap.call()(&snaps),
            shallow_cons => {
                for (snap, field) in snaps.iter_mut().zip(&self.fields) {
                    let field_to_shallow =
                        field.pure.to_shallow.map(|f| (f, field.pure.shallow_ty));
                    *snap = to_shallow(field_to_shallow, *snap);
                }
                shallow_cons.unwrap_or(self.pure.field_snaps_to_snap).call()(&snaps)
            }
        }
    }

    /// The snapshot `snap` with field `idx` replaced by `value`.
    pub fn with_field<Curr, Next>(
        &self,
        snap: vir::ExprGenCSnap<'vir, Curr, Next>,
        idx: abi::FieldIdx,
        value: vir::ExprGenSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenCSnap<'vir, Curr, Next> {
        let snaps = self
            .fields
            .iter()
            .enumerate()
            .map(|(i, field)| {
                if i == idx.as_usize() {
                    value
                } else {
                    field.read(snap)
                }
            })
            .collect();
        self.field_snaps_to_snap(snaps)
    }
}

impl<'vir> TyUsePureField<'vir> {
    /// Reads the field out of a deep or shallow snapshot; out of the shallow
    /// snapshot, it is the field's shallow snapshot.
    pub fn read<Curr, Next>(
        &self,
        snap: vir::ExprGenCSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenSnap<'vir, Curr, Next> {
        let res = match self.pure.read_shallow {
            Some((read, shallow_ty)) if snap.ty() == shallow_ty => read.call()(snap),
            _ => self.pure.read.call()(snap),
        };
        self.caster.cast_to_caller_ctx(res)
    }

    /// Get the (Ref) address of a field. Identical to the function one would
    /// call in `use_impure`.
    #[track_caller]
    pub fn field_ref<Curr, Next>(
        &self,
        self_ref: vir::ExprGenRef<'vir, Curr, Next>,
    ) -> vir::ExprGenRef<'vir, Curr, Next> {
        match self.pure.ref_to_field_ref {
            TyPureFieldRef::Constant(ref_to_field_ref) => {
                ref_to_field_ref.call()(self_ref, self.args.get_ty(), self.args.get_const())
            }
            TyPureFieldRef::Dynamic(_) => {
                panic!("field without a pure address (the value of a box)")
            }
        }
    }
}

impl<'vir> TyUsePureEnum<'vir> {
    pub fn snap_to_discr_snap<Curr, Next>(
        &self,
        snap: vir::ExprGenCSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenCSnap<'vir, Curr, Next> {
        match self.shallow_snap_to_discr_snap {
            Some((discr, shallow_ty)) if snap.ty() == shallow_ty => discr.call()(snap),
            _ => self.snap_to_discr_snap.call()(snap),
        }
    }
}
