// TODO: this lint is something we should fix; to address there should probably
//   be an indirection in error storage somewhere, maybe even in `task-encoder`?
#![allow(clippy::result_large_err)]

use std::ops::Deref;

use prusti_rustc_interface::middle::ty;
use task_encoder::{EncodeFullResult, TaskEncoder, TaskEncoderDependencies};
use vir::{
    AdtDestructor, Arity, BackendInterpretationPair, CallableIdn, CastType, CompType,
    DomainAxiomData, DomainIdnSnap, FunctionIdn, Type,
};

use crate::encoders::Pure;

use super::{
    RustTy, ViperTyDatas,
    data::*,
    generics::{GenericParams, GenericParamsEnc},
    interpretation::float::FloatDomain,
    rust_ty::RustBuiltinData,
};

pub(super) type PureTyDatas = ViperTyDatas<Pure>;

impl<'vir> TyDatas<'vir> for PureTyDatas {
    type TyData = TyPureRef<'vir>;
    type OpaqueData = TyPureOpaqueData;
    type ArrayData = TyPureArrayData<'vir>;
    type PrimitiveData = TyPurePrimData<'vir>;
    type ImmRefData = TyPureImmRefData<'vir>;
    type MutRefData = TyPureMutRefData<'vir>;
    type RawData = TyPureRawData<'vir>;
    type FieldData = TyPureFieldData<'vir>;
    type StructData = TyPureStructData<'vir>;
    type VariantData = TyPureVariantData<'vir>;
    type EnumData = TyPureEnumData<'vir>;
    type BuiltinData = TyPureBuiltinData;
}

pub type TyPure<'vir> = Ty<'vir, PureTyDatas>;
pub type TyPureParam<'vir> = <PureTyDatas as TyDatas<'vir>>::ParamData;
pub type TyPureOpaque<'vir> = <PureTyDatas as TyDatas<'vir>>::OpaqueData;
pub type TyPurePrimitive<'vir> = <PureTyDatas as TyDatas<'vir>>::PrimitiveData;
pub type TyPureImmRef<'vir> = <PureTyDatas as TyDatas<'vir>>::ImmRefData;
pub type TyPureMutRef<'vir> = <PureTyDatas as TyDatas<'vir>>::MutRefData;
pub type TyPureRaw<'vir> = <PureTyDatas as TyDatas<'vir>>::RawData;
pub type TyPureBuiltin<'vir> = <PureTyDatas as TyDatas<'vir>>::BuiltinData;

#[derive(Debug, Clone, Copy)]
pub enum TyPureBuiltinData {
    Int,
    Real,
    Set,
    Multiset,
    Seq,
    Map,
}

#[derive(Debug, Clone, Copy)]
pub struct TyPureOpaqueData {}

/// Pure data for a raw pointer. Modelled like a reference (`TyPureImmRefData`)
/// but with the pointee left opaque: the snapshot carries the address and the
/// pointer metadata, and there is no `value_access` into the pointee.
#[derive(Debug, Clone, Copy)]
pub struct TyPureRawData<'vir> {
    /// Construct the snapshot from an address and pointer metadata.
    pub(super) prim_to_snap: FunctionIdn<'vir, (vir::Ref, vir::PSnap), vir::CSnap>,
    /// Function to access the pointer address.
    #[allow(dead_code)]
    pub(super) address_access: AdtDestructor<'vir, vir::CSnap, vir::Ref>,
    /// Function to access the pointer metadata (fat pointer).
    pub(super) metadata_access: AdtDestructor<'vir, vir::CSnap, vir::PSnap>,
}

#[derive(Debug, Clone, Copy)]
pub struct TyPureArrayData<'vir> {
    /// Function to access the value at the given index.
    pub(super) index_access: FunctionIdn<'vir, (vir::CSnap, vir::CSnap), vir::PSnap>,
    /// Function to access the ref at the given index.
    pub ref_to_index_ref: vir::FunctionIdn<'vir, (vir::Ref, vir::CSnap, vir::ManyTyVal), vir::Ref>,
    /// Function to build the array-like with the elements of a sequence.
    pub(super) from_seq: FunctionIdn<'vir, vir::Seq, vir::CSnap>,
}

#[derive(Debug, Clone, Copy)]
pub struct TyPurePrimData<'vir> {
    pub kind: TyPurePrimDataKind<'vir>,
}

#[derive(Debug, Clone, Copy)]
pub enum TyPurePrimDataKind<'vir> {
    /// Rust's `bool`, represented directly by the native Viper `Bool` type:
    /// the primitive and the snapshot coincide, so the conversions are casts.
    Bool,
    Int(TyPurePrimDataInt<'vir>),
    Float(FloatDomain<'vir>),
}

/// The integer-like primitives (`char` and the integer types), whose snapshot
/// domain wraps a Viper `Int`.
#[derive(Debug, Clone, Copy)]
pub struct TyPurePrimDataInt<'vir> {
    /// Viper primitive value as argument. Returns domain.
    pub prim_to_snap: FunctionIdn<'vir, vir::Prim, vir::CSnap>,
    /// Snapshot of self as argument. Returns Viper primitive value.
    pub snap_to_prim: FunctionIdn<'vir, vir::CSnap, vir::Prim>,
}

impl<'vir> TyPurePrimData<'vir> {
    /// The Viper primitive representation of this type (the argument of
    /// [`Self::prim_to_snap`]; for floats the raw bits).
    pub fn prim_type(&self) -> vir::TypePrim<'vir> {
        match &self.kind {
            TyPurePrimDataKind::Bool => vir::TYPE_BOOL.upcast_ty(),
            TyPurePrimDataKind::Int(_) | TyPurePrimDataKind::Float(_) => vir::TYPE_INT.upcast_ty(),
        }
    }

    /// Constructs the snapshot from the Viper primitive value.
    pub fn prim_to_snap<Curr: 'vir, Next: 'vir>(
        &self,
        prim: vir::ExprGenPrim<'vir, Curr, Next>,
    ) -> vir::ExprGenCSnap<'vir, Curr, Next> {
        match &self.kind {
            TyPurePrimDataKind::Bool => prim.downcast_ty::<vir::Bool>().upcast_ty(),
            TyPurePrimDataKind::Int(int) => int.prim_to_snap.call()(prim),
            TyPurePrimDataKind::Float(float) => float.prim_to_snap.call()(prim),
        }
    }

    /// Extracts the Viper primitive value from the snapshot.
    pub fn snap_to_prim<Curr: 'vir, Next: 'vir>(
        &self,
        snap: vir::ExprGenCSnap<'vir, Curr, Next>,
    ) -> vir::ExprGenPrim<'vir, Curr, Next> {
        match &self.kind {
            TyPurePrimDataKind::Bool => snap.downcast_ty::<vir::Bool>().upcast_ty(),
            TyPurePrimDataKind::Int(int) => int.snap_to_prim.call()(snap),
            TyPurePrimDataKind::Float(_) => panic!("float snapshots have no primitive value"),
        }
    }
}

impl<'vir, D: TyDatas<'vir, PrimitiveData = TyPurePrimData<'vir>>> TyData<'vir, D> {
    pub fn expect_float(&self) -> &FloatDomain<'vir> {
        match &self.expect_primitive().kind {
            TyPurePrimDataKind::Float(fl) => fl,
            _ => panic!(),
        }
    }
}

/// Which of the two snapshots of a type that has a deep snapshot (see
/// `RustTyData::has_deep_snapshot`) a snapshot is, or is to be read. The
/// single snapshot of any other type counts as deep, since nothing is left out
/// of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapDepth {
    /// Includes the values behind the mutable references.
    Deep,
    /// Only the addresses (and metadata) of the mutable references.
    Shallow,
}

impl SnapDepth {
    /// Which snapshot `snap` is, given the type of the shallow snapshot if the
    /// type has a deep one. A snapshot tells only by its Viper type,
    /// and this is where it is read.
    pub fn of<'vir, T: vir::CompType, U: vir::CompType>(
        snap: &'vir impl vir::HasType<'vir, T>,
        shallow_ty: Option<vir::Type<'vir, U>>,
    ) -> Self {
        match shallow_ty {
            Some(shallow_ty) if snap.ty_dyn() == shallow_ty.as_dyn() => SnapDepth::Shallow,
            _ => SnapDepth::Deep,
        }
    }
}

/// Something that depends on which snapshot of a type it is used with (see
/// `SnapDepth`), such as the function reading a field out of it: `deep` for
/// the deep snapshot, and `shallow` for the shallow one, with the type that
/// tells it apart, if the type has a deep snapshot.
#[derive(Debug, Clone, Copy)]
pub struct BySnapDepth<'vir, T> {
    pub(super) deep: T,
    pub(super) shallow: Option<(T, vir::TypeSnap<'vir>)>,
}

impl<'vir, T: Copy> BySnapDepth<'vir, T> {
    /// Whether the type has a deep snapshot, and so one for each depth.
    pub fn has_deep_snapshot(&self) -> bool {
        self.shallow.is_some()
    }

    /// Which snapshot `snap` is.
    pub fn depth<K: vir::CompType>(&self, snap: &'vir impl vir::HasType<'vir, K>) -> SnapDepth {
        SnapDepth::of(snap, self.shallow.map(|(_, ty)| ty))
    }

    /// The one for snapshots of the given depth; a type without a deep
    /// snapshot has the same for both.
    pub fn get(&self, depth: SnapDepth) -> T {
        match (depth, self.shallow) {
            (SnapDepth::Shallow, Some((shallow, _))) => shallow,
            _ => self.deep,
        }
    }

    /// The one for `snap`.
    pub fn for_snap<K: vir::CompType>(&self, snap: &'vir impl vir::HasType<'vir, K>) -> T {
        self.get(self.depth(snap))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TyPureImmRefData<'vir> {
    /// Construct domain from a `Ref` value.
    pub(super) prim_to_snap: FunctionIdn<'vir, (vir::Ref, vir::PSnap, vir::PSnap), vir::CSnap>,
    /// Function to access the referee.
    pub(super) deref_access: AdtDestructor<'vir, vir::CSnap, vir::Ref>,
    /// Function to access the reference metadata (fat pointer).
    pub(super) metadata_access: AdtDestructor<'vir, vir::CSnap, vir::PSnap>,
    /// Function to access the snapshot value.
    pub(super) value_access: AdtDestructor<'vir, vir::CSnap, vir::PSnap>,
}

#[derive(Debug, Clone, Copy)]
pub struct TyPureMutRefData<'vir> {
    /// Construct the deep snapshot from a `Ref` value.
    pub(super) prim_to_deep_snap: FunctionIdn<'vir, (vir::Ref, vir::PSnap, vir::PSnap), vir::CSnap>,
    /// Construct the shallow snapshot from a `Ref` value.
    pub(super) prim_to_shallow_snap: FunctionIdn<'vir, (vir::Ref, vir::PSnap), vir::CSnap>,
    /// Functions to access the address and the metadata.
    pub(super) deref_access: BySnapDepth<'vir, AdtDestructor<'vir, vir::CSnap, vir::Ref>>,
    pub(super) metadata_access: BySnapDepth<'vir, AdtDestructor<'vir, vir::CSnap, vir::PSnap>>,
    /// Function to access the referent's value, in the deep snapshot only.
    pub(super) value_access: AdtDestructor<'vir, vir::CSnap, vir::PSnap>,
}

/// The hardcoded extras of a `Box`: its pointer metadata, read out of the raw
/// pointer it stores (all take the snapshot of the box's `Unique` field, as
/// does the `TyPureFieldRef::Dynamic` address of its value field).
#[derive(Debug, Clone, Copy)]
pub struct TyPureBoxData<'vir> {
    pub(super) metadata_access: FunctionIdn<'vir, vir::CSnap, vir::PSnap>,
    /// The `Unique` snapshot with its raw pointer replaced by the given address
    /// and metadata.
    pub(super) mk_unique: FunctionIdn<'vir, (vir::CSnap, vir::Ref, vir::PSnap), vir::CSnap>,
}

#[derive(Debug, Clone, Copy)]
pub struct TyPureStructData<'vir> {
    /// Construct domain from snapshots of fields or for primitive types
    /// from the single Viper primitive value. The shallow snapshot is built
    /// from the shallow snapshots of the fields.
    pub(super) field_snaps_to_snap: BySnapDepth<'vir, FunctionIdn<'vir, vir::ManySnap, vir::CSnap>>,
    /// The hardcoded extras when this struct is a `Box`.
    pub(super) box_data: Option<TyPureBoxData<'vir>>,
}

#[derive(Debug, Clone, Copy)]
pub struct TyPureFieldData<'vir> {
    pub(super) read: BySnapDepth<'vir, AdtDestructor<'vir, vir::CSnap, vir::Snap>>,
    /// The field type's shallow snapshot and conversion into it (see
    /// `TyPureRef::to_shallow`). Only the deep snapshot of the type holds the
    /// field's deep snapshot.
    pub(super) shallow_ty: vir::TypeSnap<'vir>,
    pub(super) to_shallow: Option<FunctionIdn<'vir, vir::CSnap, vir::CSnap>>,
    pub(super) ref_to_field_ref: TyPureFieldRef<'vir>,
}

/// The (Ref) address of a field, see `RustFieldAddress`.
#[derive(Debug, Clone, Copy)]
pub enum TyPureFieldRef<'vir> {
    /// A pure function of the struct's `Ref`.
    Constant(FunctionIdn<'vir, (vir::Ref, vir::ManyTyVal, vir::ManyCSnap), vir::Ref>),
    /// A function of a snapshot (for the value of a `Box`: that of its
    /// `Unique` field, where the pointer is stored), i.e. heap-dependent given
    /// the `Ref` (see the impure encoder).
    Dynamic(FunctionIdn<'vir, vir::CSnap, vir::Ref>),
}

#[derive(Debug, Clone, Copy)]
pub struct TyPureEnumData<'vir> {
    #[allow(dead_code)]
    pub(super) discr_ty: vir::TypeSnap<'vir>,
    #[allow(dead_code)]
    pub(super) discr_prim: TyPurePrimitive<'vir>,
    pub(super) snap_to_discr_snap: BySnapDepth<'vir, FunctionIdn<'vir, vir::CSnap, vir::CSnap>>,
}

#[derive(Debug, Clone, Copy)]
pub struct TyPureVariantData<'vir> {
    pub discr: vir::ExprCSnap<'vir>,
}

/// You probably never want to use this, use `TyUsePureEnc` instead.
/// Note: there should never be a dependency on `TyImpureEnc` inside this
/// encoder!
pub(super) type TyPureEnc = super::TyEnc<Pure>;

#[derive(Debug, Clone, Copy)]
pub struct TyPureRef<'vir> {
    /// The (deep) snapshot, including the values behind mutable references.
    pub snapshot: vir::TypeSnap<'vir>,
    /// The snapshot without the values behind mutable references. The same as
    /// `snapshot` if the type has no deep snapshot.
    pub shallow_snapshot: vir::TypeSnap<'vir>,
    /// Converts the deep snapshot into the shallow one, if they differ.
    pub to_shallow: Option<FunctionIdn<'vir, vir::CSnap, vir::CSnap>>,
    pub unreachable_to_snap: FunctionIdn<'vir, (vir::ManyTyVal, vir::ManyCSnap), vir::Snap>,
}

impl<'vir> task_encoder::OutputRefAny for TyPureRef<'vir> {}

#[derive(Debug, Clone, Copy)]
pub struct TyPureEncLocal<'vir> {
    unreachable_to_snap: vir::Function<'vir>,
    /// Other functions related to this type.
    functions: &'vir [vir::Function<'vir>],
    kind: TyPureEncLocalKind<'vir>,
    /// Whether this encodes something the user writes rather than something
    /// rustc or the encoding adds, which the simplifier may fold away (see
    /// `add_user_adt`).
    user_level: bool,
}

#[derive(Debug, Clone, Copy)]
pub enum TyPureEncLocalKind<'vir> {
    Domain {
        domain: vir::Domain<'vir>,
        literal_inverse: Option<vir::simplify::LiteralInverse<'vir>>,
    },
    Adt {
        adt: vir::Adt<'vir>,
        discr_fn: Option<vir::Function<'vir>>,
        /// The ADT of the shallow snapshot, if the type has a deep one.
        shallow: Option<(vir::Adt<'vir>, Option<vir::Function<'vir>>)>,
    },
    None,
}

#[derive(Debug, Clone, Copy)]
pub enum TyPureEncError {}

impl TaskEncoder for TyPureEnc {
    task_encoder::encoder_cache!(TyPureEnc);
    const ENCODER_NAME: &'static str = "type pure encoder";
    type TaskDescription<'vir> = RustTy<'vir>;

    type OutputRef<'vir> = TyPureRef<'vir>;
    type OutputFullDependency<'vir> = TyPure<'vir>;

    /// Nothing is encoded here for generic Param types: the `s_Param` adt is
    /// emitted by `CastersEnc<Pure>`, which knows the variants (one per
    /// generic cast pair encoded in the program).
    type OutputFullLocal<'vir> = Option<TyPureEncLocal<'vir>>;

    type EncodingError = TyPureEncError;

    fn task_to_key<'vir>(task: &Self::TaskDescription<'vir>) -> Self::TaskKey<'vir> {
        *task
    }

    fn do_encode_full<'vir>(
        task_key: &Self::TaskKey<'vir>,
        deps: &mut TaskEncoderDependencies<'vir, Self>,
    ) -> EncodeFullResult<'vir, Self> {
        vir::with_vcx(|vcx| {
            let mut builder = TyPureBuilder::new(deps, vcx, task_key);
            let output_ref = builder.output_ref();
            deps.emit_output_ref(*task_key, output_ref)?;

            let specifics = match &task_key.specifics {
                TySpecifics::Param(param) => {
                    // No domain for generic params: the `s_Param` adt is
                    // emitted by `CastersEnc<Pure>` (one variant per generic
                    // cast pair).
                    TySpecifics::Param(super::kinds::param::ty_pure(param, deps, &mut builder)?)
                }
                TySpecifics::Opaque(opaque) => {
                    let builder = builder.set_domain_builder();
                    TySpecifics::Opaque(super::kinds::opaque::ty_pure(opaque, deps, builder)?)
                }
                TySpecifics::ArrayLike(array) => {
                    let builder = builder.set_domain_builder();
                    TySpecifics::ArrayLike(super::kinds::arraylike::ty_pure(array, deps, builder)?)
                }
                TySpecifics::Primitive(prim) => TySpecifics::Primitive(
                    super::kinds::primitive::ty_pure(vcx, prim, deps, &mut builder)?,
                ),
                TySpecifics::ImmRef(immref) => {
                    let builder = builder.set_adt_builder();
                    TySpecifics::ImmRef(super::kinds::immref::ty_pure(
                        task_key, immref, deps, builder,
                    )?)
                }
                TySpecifics::MutRef(mutref) => {
                    let builder = builder.set_adt_builder();
                    TySpecifics::MutRef(super::kinds::mutref::ty_pure(
                        task_key, mutref, deps, builder,
                    )?)
                }
                TySpecifics::Raw(raw) => {
                    let builder = builder.set_adt_builder();
                    TySpecifics::Raw(super::kinds::raw::ty_pure(task_key, raw, deps, builder)?)
                }
                TySpecifics::StructLike(structlike) => {
                    let builder = builder.set_adt_builder();
                    TySpecifics::StructLike(super::kinds::structlike::ty_pure(
                        task_key, structlike, deps, builder,
                    )?)
                }
                TySpecifics::EnumLike(enumlike) => {
                    let builder = builder.set_adt_builder();
                    TySpecifics::EnumLike(super::kinds::enumlike::ty_pure(
                        task_key, enumlike, deps, builder,
                    )?)
                }
                TySpecifics::Builtin(builtin) => {
                    TySpecifics::Builtin(super::kinds::builtin::ty_pure(builtin, &mut builder)?)
                }
            };
            let output = TyData::new(output_ref, specifics).alloc();
            Ok((Some(builder.build()), output))
        })
    }

    fn emit_outputs<'vir>(program: &mut task_encoder::Program<'vir>) {
        for output in Self::all_outputs_local(program) {
            let Some(output) = output else {
                continue;
            };
            program.add_function(output.unreachable_to_snap);
            for function in output.functions {
                program.add_function(function);
            }
            match output.kind {
                TyPureEncLocalKind::Domain {
                    domain,
                    literal_inverse,
                } => {
                    if output.user_level {
                        program.add_user_domain(domain);
                    } else {
                        program.add_domain(domain);
                    }
                    if let Some(literal_inverse) = literal_inverse {
                        program.add_literal_inverse(literal_inverse);
                    }
                }
                TyPureEncLocalKind::Adt {
                    adt,
                    discr_fn,
                    shallow,
                } => {
                    for (adt, discr_fn) in std::iter::once((adt, discr_fn)).chain(shallow) {
                        if output.user_level {
                            program.add_user_adt(adt);
                        } else {
                            program.add_adt(adt);
                        }
                        if let Some(discr_fn) = discr_fn {
                            program.add_function(discr_fn);
                        }
                    }
                }
                TyPureEncLocalKind::None => {}
            }
        }
    }
}

#[repr(transparent)]
pub(crate) struct DomainBuilder<'vir>(TyPureBuilder<'vir>);

impl<'vir> DomainBuilder<'vir> {
    pub(crate) fn data(&mut self) -> &mut DomainBuilderData<'vir> {
        match &mut self.0.data {
            BuilderData::Domain(data) => data,
            _ => panic!("not a Domain builder"),
        }
    }
}

impl<'vir> Deref for DomainBuilder<'vir> {
    type Target = TyPureBuilder<'vir>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[repr(transparent)]
pub(crate) struct AdtBuilder<'vir>(TyPureBuilder<'vir>);

impl<'vir> AdtBuilder<'vir> {
    pub(crate) fn data(&mut self) -> &mut AdtBuilderData<'vir> {
        match &mut self.0.data {
            BuilderData::Adt(data) => data,
            _ => panic!("not an ADT builder"),
        }
    }
}

impl<'vir> Deref for AdtBuilder<'vir> {
    type Target = TyPureBuilder<'vir>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

pub(crate) struct TyPureBuilder<'vir> {
    pub(crate) vcx: &'vir vir::VirCtxt<'vir>,
    name: vir::ViperIdent<'vir>,
    self_type: vir::TypeSnap<'vir>,
    /// The name and type of the shallow snapshot's ADT, if the type has a deep
    /// snapshot (see `RustTyData::has_deep_snapshot`).
    shallow: Option<(vir::ViperIdent<'vir>, vir::TypeSnap<'vir>)>,
    to_shallow: Option<FunctionIdn<'vir, vir::CSnap, vir::CSnap>>,
    unreachable_to_snap: FunctionIdn<'vir, (vir::ManyTyVal, vir::ManyCSnap), vir::Snap>,
    pub(super) params: GenericParams<'vir>,
    data: BuilderData<'vir>,
    /// Whether this encodes something the user writes rather than something
    /// rustc or the encoding adds, which the simplifier may fold away (see
    /// `add_user_adt`).
    user_level: bool,
}

pub enum BuilderData<'vir> {
    Adt(AdtBuilderData<'vir>),
    Domain(DomainBuilderData<'vir>),
    None,
}

#[derive(Default)]
pub(crate) struct AdtBuilderData<'vir> {
    /// The ADT of the (deep) snapshot.
    deep: SnapAdtData<'vir>,
    /// The ADT of the shallow snapshot, used only if the type has a deep
    /// snapshot (see `has_deep_snapshot`).
    shallow: SnapAdtData<'vir>,
    /// Other related functions (for example Ref field accessors).
    functions: Vec<vir::Function<'vir>>,
}

/// The parts of the ADT of one of a type's snapshots.
#[derive(Default)]
struct SnapAdtData<'vir> {
    constructors: Vec<vir::AdtConstructor<'vir>>,
    discr_fn: Option<DiscrFnBuilder<'vir>>,
}

#[derive(Default)]
pub(crate) struct DomainBuilderData<'vir> {
    axioms: Vec<vir::DomainAxiom<'vir>>,
    functions: Vec<vir::DomainFunction<'vir>>,
    interpretation: Option<&'vir [&'vir BackendInterpretationPair<'vir>]>,
    literal_inverse: Option<vir::simplify::LiteralInverse<'vir>>,
}

#[derive(Clone, Copy)]
enum DiscrFnBuilder<'vir> {
    Building {
        param: vir::LocalDeclCSnap<'vir>,
        recv: vir::ExprCSnap<'vir>,
        acc: vir::ExprCSnap<'vir>,
    },
    Built(vir::Function<'vir>),
}

impl<'vir> TyPureBuilder<'vir> {
    pub(crate) fn new<E: TaskEncoder>(
        deps: &mut TaskEncoderDependencies<'vir, E>,
        vcx: &'vir vir::VirCtxt<'vir>,
        ty: RustTy<'vir>,
    ) -> Self {
        let params = deps.require_dep::<GenericParamsEnc>(ty.params).unwrap();
        let name = vir::ViperIdent::new(vir::vir_format!(vcx, "s_{}", ty.name()));
        // The `Int`/`Real` builtins and Rust's `bool` are represented directly
        // by the native Viper `Int`/`Perm`/`Bool` types; nothing is emitted
        // for them.
        let self_type = match &ty.specifics {
            TySpecifics::Builtin(RustBuiltinData::Int) => vir::TYPE_INT.upcast_ty(),
            TySpecifics::Builtin(RustBuiltinData::Real) => vir::TYPE_PERM.upcast_ty(),
            // The collection builtins are encoded at their most generic
            // instantiation, so the elements are generic snapshots.
            TySpecifics::Builtin(RustBuiltinData::Set(inner)) => {
                assert!(inner.decompose(ty.params).ty.specifics.is_param());
                vcx.mk_ty_set(vir::TYPE_PSNAP).upcast_ty()
            }
            TySpecifics::Builtin(RustBuiltinData::Multiset(inner)) => {
                assert!(inner.decompose(ty.params).ty.specifics.is_param());
                vcx.mk_ty_multiset(vir::TYPE_PSNAP).upcast_ty()
            }
            TySpecifics::Builtin(RustBuiltinData::Seq(inner)) => {
                assert!(inner.decompose(ty.params).ty.specifics.is_param());
                vcx.mk_ty_seq(vir::TYPE_PSNAP).upcast_ty()
            }
            TySpecifics::Builtin(RustBuiltinData::Map(inner1, inner2)) => {
                assert!(inner1.decompose(ty.params).ty.specifics.is_param());
                assert!(inner2.decompose(ty.params).ty.specifics.is_param());
                vcx.mk_ty_map(vir::TYPE_PSNAP, vir::TYPE_PSNAP).upcast_ty()
            }
            TySpecifics::Primitive(prim) if prim.is_bool() => vir::TYPE_BOOL.upcast_ty(),
            _ => DomainIdnSnap::new(name, 0)(),
        };
        // The names of the shallow snapshot and its conversion are separated
        // from the type's name by a `$`, which a type's name contains only in
        // the pairs that `ViperIdent::sanitize` writes. Joined by `_`, they
        // could be the names of the snapshots of other types (e.g. of
        // `Foo_shallow` next to `Foo`).
        let shallow = ty.has_deep_snapshot.then(|| {
            let name = vir::ViperIdent::new(vir::vir_format!(vcx, "{name}$shallow"));
            (name, DomainIdnSnap::new(name, 0)())
        });
        let to_shallow = shallow.map(|(_, shallow_type)| {
            FunctionIdn::new(
                vir::ViperIdent::new(vir::vir_format!(vcx, "{name}$to_shallow")),
                self_type.downcast_ty(),
                shallow_type.downcast_ty(),
            )
        });
        let unreachable_to_snap = FunctionIdn::new(
            vir::ViperIdent::new(vir::vir_format!(vcx, "{name}_unreachable")),
            (params.ty_args(), params.const_args()),
            self_type,
        );
        TyPureBuilder {
            vcx,
            name,
            self_type,
            shallow,
            to_shallow,
            unreachable_to_snap,
            params,
            data: BuilderData::None,
            user_level: ty.user_level,
        }
    }

    pub(crate) fn self_type(&self) -> vir::TypeCSnap<'vir> {
        self.self_type.downcast_ty()
    }

    /// The type of the shallow snapshot (the same as `self_type` if the type
    /// has no deep snapshot).
    fn shallow_snapshot(&self) -> vir::TypeSnap<'vir> {
        self.shallow.map_or(self.self_type, |(_, ty)| ty)
    }

    /// `deep` for the deep snapshot and `shallow` for the shallow one, which
    /// is given if and only if the type has a separate ADT for it.
    pub(crate) fn by_snap_depth<T>(&self, deep: T, shallow: Option<T>) -> BySnapDepth<'vir, T> {
        assert_eq!(shallow.is_some(), self.has_deep_snapshot());
        BySnapDepth {
            deep,
            shallow: shallow.map(|shallow| (shallow, self.shallow_snapshot())),
        }
    }

    /// Whether the type has a deep snapshot (see
    /// `RustTyData::has_deep_snapshot`), and so a separate ADT for its shallow
    /// one.
    pub(crate) fn has_deep_snapshot(&self) -> bool {
        self.shallow.is_some()
    }

    pub(crate) fn output_ref(&self) -> TyPureRef<'vir> {
        TyPureRef {
            snapshot: self.self_type,
            shallow_snapshot: self.shallow_snapshot(),
            to_shallow: self.to_shallow,
            unreachable_to_snap: self.unreachable_to_snap,
        }
    }

    pub(crate) fn set_domain_builder(&mut self) -> &mut DomainBuilder<'vir> {
        match &mut self.data {
            BuilderData::Adt(_) => panic!("already an ADT builder"),
            BuilderData::Domain(_) => {}
            data @ BuilderData::None => {
                *data = BuilderData::Domain(DomainBuilderData::default());
            }
        }
        // SAFETY: `DomainBuilder` is repr transparent
        let builder = self as *mut Self as *mut DomainBuilder<'vir>;
        unsafe { &mut *builder }
    }

    pub(crate) fn set_adt_builder(&mut self) -> &mut AdtBuilder<'vir> {
        match &mut self.data {
            BuilderData::Domain(_) => panic!("already a Domain builder"),
            BuilderData::Adt(_) => {}
            data @ BuilderData::None => {
                *data = BuilderData::Adt(AdtBuilderData::default());
            }
        }
        // SAFETY: `AdtBuilder` is repr transparent
        let builder = self as *mut Self as *mut AdtBuilder<'vir>;
        unsafe { &mut *builder }
    }

    pub(crate) fn build(self) -> TyPureEncLocal<'vir> {
        vir::with_vcx(|vcx| {
            let unreachable_to_snap = vcx.mk_function(
                self.unreachable_to_snap,
                (self.params.ty_decls(), self.params.const_decls()),
                &[],
                vcx.alloc_array(&[vcx.mk_bool::<false>()]),
                None,
                None,
            );
            let functions = match &self.data {
                BuilderData::Adt(data) => data.functions.as_slice(),
                _ => &[],
            };
            let functions = vcx.alloc_slice(functions);
            let user_level = self.user_level;
            let kind = self.build_kind();
            TyPureEncLocal {
                unreachable_to_snap,
                kind,
                functions,
                user_level,
            }
        })
    }

    fn build_kind(self) -> TyPureEncLocalKind<'vir> {
        match self.data {
            BuilderData::Domain(data) => {
                let domain = self.vcx.mk_domain(
                    self.name,
                    &[],
                    self.vcx.alloc_slice(data.axioms.as_slice()),
                    self.vcx.alloc_slice(data.functions.as_slice()),
                    data.interpretation,
                );
                TyPureEncLocalKind::Domain {
                    domain,
                    literal_inverse: data.literal_inverse,
                }
            }
            BuilderData::Adt(data) => {
                let adt = self.vcx.mk_adt(
                    self.name,
                    &[],
                    self.vcx.alloc_slice(data.deep.constructors.as_slice()),
                );
                let built = |df: Option<DiscrFnBuilder<'vir>>| {
                    df.map(|df| {
                        let DiscrFnBuilder::Built(df) = df else {
                            panic!("discriminant function not built");
                        };
                        df
                    })
                };
                let discr_fn = built(data.deep.discr_fn);
                let shallow = self.shallow.map(|(name, _)| {
                    let adt = self.vcx.mk_adt(
                        name,
                        &[],
                        self.vcx.alloc_slice(data.shallow.constructors.as_slice()),
                    );
                    (adt, built(data.shallow.discr_fn))
                });
                TyPureEncLocalKind::Adt {
                    adt,
                    discr_fn,
                    shallow,
                }
            }
            // Natively-represented types (`Int`/`Real`/`bool`) emit nothing.
            BuilderData::None => TyPureEncLocalKind::None,
        }
    }
}

impl<'vir> AdtBuilder<'vir> {
    /// A constructor of the (deep) snapshot.
    pub(crate) fn constructor<A: vir::Arity>(
        &mut self,
        prefix: &str,
        fields: A::Tys<'vir>,
        discr: Option<vir::ExprCSnap<'vir>>,
    ) -> (
        FunctionIdn<'vir, A, vir::CSnap>,
        Vec<vir::AdtDestructor<'vir, vir::CSnap, vir::Dyn>>,
    ) {
        self.constructor_of::<A>(SnapDepth::Deep, prefix, fields, discr)
    }

    /// A constructor of the shallow snapshot's ADT (see `has_deep_snapshot`).
    pub(crate) fn shallow_constructor<A: vir::Arity>(
        &mut self,
        prefix: &str,
        fields: A::Tys<'vir>,
        discr: Option<vir::ExprCSnap<'vir>>,
    ) -> (
        FunctionIdn<'vir, A, vir::CSnap>,
        Vec<vir::AdtDestructor<'vir, vir::CSnap, vir::Dyn>>,
    ) {
        assert!(self.has_deep_snapshot());
        self.constructor_of::<A>(SnapDepth::Shallow, prefix, fields, discr)
    }

    /// The name and type of the snapshot of the given depth.
    fn snap_name_and_type(
        &self,
        depth: SnapDepth,
    ) -> (vir::ViperIdent<'vir>, vir::TypeCSnap<'vir>) {
        match depth {
            SnapDepth::Deep => (self.name, self.self_type()),
            SnapDepth::Shallow => {
                let (name, ty) = self.shallow.unwrap();
                (name, ty.downcast_ty())
            }
        }
    }

    /// The ADT of the snapshot of the given depth.
    fn snap_adt(&mut self, depth: SnapDepth) -> &mut SnapAdtData<'vir> {
        match depth {
            SnapDepth::Deep => &mut self.data().deep,
            SnapDepth::Shallow => &mut self.data().shallow,
        }
    }

    fn constructor_of<A: vir::Arity>(
        &mut self,
        depth: SnapDepth,
        prefix: &str,
        fields: A::Tys<'vir>,
        discr: Option<vir::ExprCSnap<'vir>>,
    ) -> (
        FunctionIdn<'vir, A, vir::CSnap>,
        Vec<vir::AdtDestructor<'vir, vir::CSnap, vir::Dyn>>,
    ) {
        let name = format!("{prefix}cons");
        let (self_name, self_ty) = self.snap_name_and_type(depth);
        assert!(
            self.snap_adt(depth).discr_fn.is_none() || discr.is_some(),
            "discr was passed previously, but now it wasn't"
        );
        let name = vir::vir_format!(self.vcx, "{self_name}_{name}",);
        let locals = self.vcx.alloc_slice(
            &A::params(fields)
                .into_iter()
                .enumerate()
                .map(|(i, ty)| {
                    self.vcx
                        .mk_local_decl(vir::vir_format!(self.vcx, "{self_name}_{prefix}{i}",), ty)
                })
                .collect::<Vec<_>>(),
        );
        let constructor = self.vcx.mk_adt_constructor(name, locals);
        self.snap_adt(depth).constructors.push(constructor);
        let ident = FunctionIdn::new(vir::ViperIdent::new(name), fields, self_ty);
        if let Some(discr) = discr {
            let df = self.snap_adt(depth).discr_fn.take().map(|df| {
                let DiscrFnBuilder::Building { param, recv, acc } = df else {
                    panic!("discriminant function was already built");
                };
                let acc = self.vcx.mk_ternary_expr(
                    self.vcx.mk_adt_discriminator_expr(recv, name),
                    discr,
                    acc,
                );
                DiscrFnBuilder::Building { param, recv, acc }
            });
            let df = df.unwrap_or_else(|| {
                let param = self.vcx.mk_local_decl("self", self_ty);
                DiscrFnBuilder::Building {
                    param,
                    recv: self.vcx.mk_local_ex(param),
                    acc: discr,
                }
            });
            self.snap_adt(depth).discr_fn = Some(df)
        }
        (
            ident,
            locals
                .iter()
                .map(|arg| self.vcx.mk_adt_destructor(arg.name, self_ty, arg.ty))
                .collect(),
        )
    }

    pub(crate) fn build_discr_fn(
        &mut self,
        ty: vir::TypeCSnap<'vir>,
    ) -> vir::FunctionIdn<'vir, vir::CSnap, vir::CSnap> {
        self.build_discr_fn_of(SnapDepth::Deep, ty)
    }

    /// The discriminant function of the shallow snapshot (see `has_deep_snapshot`).
    pub(crate) fn build_shallow_discr_fn(
        &mut self,
        ty: vir::TypeCSnap<'vir>,
    ) -> vir::FunctionIdn<'vir, vir::CSnap, vir::CSnap> {
        assert!(self.has_deep_snapshot());
        self.build_discr_fn_of(SnapDepth::Shallow, ty)
    }

    fn build_discr_fn_of(
        &mut self,
        depth: SnapDepth,
        ty: vir::TypeCSnap<'vir>,
    ) -> vir::FunctionIdn<'vir, vir::CSnap, vir::CSnap> {
        let (self_name, self_ty) = self.snap_name_and_type(depth);
        let param = self.vcx.mk_local_decl("self", self_ty);
        let ident = FunctionIdn::new(
            vir::ViperIdent::new(vir::vir_format!(self.vcx, "{}_discr", self_name)),
            param.ty,
            ty,
        );
        let (expr, posts) = if let Some(df) = self.snap_adt(depth).discr_fn {
            let DiscrFnBuilder::Building { acc, .. } = df else {
                panic!("discriminant function already built");
            };
            (Some(acc), &[][..])
        } else {
            // We get here if we didn't add any constructors to the ADT (i.e.
            // this is an empty enum = uninhabitable type). Viper forbids this
            // (see silver#693, silver#696), so here we will just add a dummy
            // constructor that won't actually be used by the encoders. Instead
            // we encode the uninhabitability by adding an `ensures false` to
            // the discriminant function.
            // TODO: https://github.com/Aurel300/prusti-dev/pull/89#discussion_r2263306839
            let name = vir::vir_format!(self.vcx, "{self_name}_DummyConstructor",);
            let constructor = self.vcx.mk_adt_constructor::<(), !, vir::Dyn>(name, &[]);
            self.snap_adt(depth).constructors.push(constructor);
            (None, self.vcx.alloc_slice(&[self.vcx.mk_bool::<false>()]))
        };
        let built_fn = self
            .vcx
            .mk_function(ident, (param,), &[], posts, None, expr);
        self.snap_adt(depth).discr_fn = Some(DiscrFnBuilder::Built(built_fn));
        ident
    }

    /// Defines the `to_shallow` function (see `TyPureRef::to_shallow`) with
    /// the body `expr`, given the deep snapshot `snap`.
    pub(crate) fn define_to_shallow(
        &mut self,
        expr: impl FnOnce(&mut Self, vir::ExprCSnap<'vir>) -> Option<vir::ExprCSnap<'vir>>,
    ) {
        let ident = self.to_shallow.unwrap();
        let decl = self.vcx.mk_local_decl("snap", self.self_type());
        let body = expr(self, self.vcx.mk_local_ex(decl));
        let function = self.vcx.mk_function(ident, (decl,), &[], &[], None, body);
        self.data().functions.push(function);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn function<A: Arity, T: CompType>(
        &mut self,
        name: &str,
        args: A::Tys<'vir>,
        ret: vir::Type<'vir, T>,
        params: A::Locals<'_, 'vir>,
        pres: &[vir::ExprBool<'vir>],
        posts: &[vir::ExprBool<'vir>],
        expr: Option<vir::Expr<'vir, T>>,
    ) -> FunctionIdn<'vir, A, T> {
        let name = vir::vir_format!(self.vcx, "{}_{name}", self.name);
        let ident = FunctionIdn::new(vir::ViperIdent::new(name), args, ret);
        let function = self.vcx.mk_function(
            ident,
            params,
            self.vcx.alloc_slice(pres),
            self.vcx.alloc_slice(posts),
            None,
            expr,
        );
        self.data().functions.push(function);
        ident
    }
}

impl<'vir> DomainBuilder<'vir> {
    pub(crate) fn function<A: Arity, T: CompType>(
        &mut self,
        name: &str,
        args: A::Tys<'vir>,
        ret: Type<'vir, T>,
    ) -> FunctionIdn<'vir, A, T> {
        let name = vir::vir_format!(self.vcx, "{}_{name}", self.name);
        let ident = FunctionIdn::new(vir::ViperIdent::new(name), args, ret);
        let function = self.vcx.mk_domain_function(ident, false, None);
        self.data().functions.push(function);
        ident
    }

    pub(crate) fn backend_func<A: Arity, T: CompType>(
        &mut self,
        name: &str,
        args: A::Tys<'vir>,
        ret: Type<'vir, T>,
        interpretation: Option<&'vir str>,
    ) -> FunctionIdn<'vir, A, T> {
        let name = vir::vir_format!(self.vcx, "{}_{name}", self.name);
        let ident = FunctionIdn::new(vir::ViperIdent::new(name), args, ret);
        let function = self.vcx.mk_domain_function(ident, false, interpretation);
        self.data().functions.push(function);
        ident
    }

    pub(crate) fn axiom(&mut self, name: &str, expr: vir::ExprBool<'vir>) {
        let name = vir::vir_format!(self.vcx, "{}_ax_{name}", self.name);
        let axiom = self.vcx.alloc(DomainAxiomData { name, expr });
        self.data().axioms.push(axiom);
    }

    /// Declares that `outer(inner(k)) == k` for every integer literal `k` in
    /// one of the inclusive `ranges`, so that the simplifier can fold such
    /// applications (see [`vir::simplify::LiteralInverse`]).
    pub(crate) fn literal_inverse<A1: Arity, T1: CompType, A2: Arity, T2: CompType>(
        &mut self,
        outer: FunctionIdn<'vir, A1, T1>,
        inner: FunctionIdn<'vir, A2, T2>,
        ranges: &'vir [(vir::ExprInt<'vir>, vir::ExprInt<'vir>)],
    ) {
        let data = self.data();
        assert!(
            data.literal_inverse.is_none(),
            "a domain declares at most one literal inverse"
        );
        data.literal_inverse = Some(vir::simplify::LiteralInverse {
            outer: outer.name(),
            inner: inner.name(),
            ranges,
        });
    }

    pub(crate) fn set_interpretation(
        &mut self,
        interp: &'vir [&'vir BackendInterpretationPair<'vir>],
    ) {
        self.data().interpretation = Some(interp);
    }
}

impl<'vir> TyPurePrimData<'vir> {
    pub fn expr_from_bits(&self, ty: ty::Ty<'vir>, value: u128) -> vir::ExprPrim<'vir> {
        match &self.kind {
            TyPurePrimDataKind::Bool => {
                vir::with_vcx(|vcx| vcx.mk_const_expr(vir::ConstData::Bool(value != 0)))
            }
            TyPurePrimDataKind::Int(_) => {
                vir::with_vcx(|vcx| vcx.mk_int_from_bits(ty, value).upcast_ty())
            }
            // The float prim_to_snap takes the raw bits as an unsigned integer.
            TyPurePrimDataKind::Float(_) => {
                vir::with_vcx(|vcx| vcx.mk_const_expr(vir::ConstData::Int(value)))
            }
        }
    }
}
