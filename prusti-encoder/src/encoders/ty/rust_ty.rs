use std::{cell::RefCell, ops::Deref};

use prusti_interface::environment::EnvQuery;
use prusti_rustc_interface::{
    abi,
    data_structures::fx::FxHashMap,
    hir::attrs::LangItem,
    index,
    middle::ty,
    span::{def_id::DefId, symbol},
};

thread_local! {
    /// Whether an ADT constructs a deep snapshot (see
    /// `RustTyData::construct_deep_snapshot`), by its definition.
    static ADT_CONSTRUCTS_DEEP_SNAPSHOT: RefCell<FxHashMap<DefId, bool>> =
        RefCell::new(FxHashMap::default());
}

use super::{
    data::*,
    generics::{GArgs, GParams},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RustTyDecomposition<'tcx> {
    pub ty: RustTy<'tcx>,
    pub args: GArgs<'tcx>,
}

impl<'tcx> RustTyDecomposition<'tcx> {
    fn new(ty: RustTy<'tcx>, args: GArgs<'tcx>) -> Self {
        ty.params.check(args.args());
        RustTyDecomposition { ty, args }
    }

    /// Decomposes a rustc `ty::Ty` into the core type used to generate a Viper
    /// domain/predicate and its type arguments (not used for the Viper
    /// definition). For example, for the function:
    /// ```no_run
    /// struct MyStruct<I: Iterator> {
    ///     field: I::Item
    /// }
    /// fn foo<T: Iterator<Item = i32>>(x: MyStruct<T>) { ... }
    /// ```
    /// when encoding the argument type, this should be called as
    /// ```no_run
    /// let decomp = from_ty(tcx, "MyStruct<T>", "<T: Iterator<Item = i32>>")
    /// // which yields
    /// RustTyDecomposition {
    ///     ty: TyData { params: "<I: Iterator>", specifics: "MyStruct(I::Item)" }
    ///     args: GArgs { args: "<T>", context: "<T: Iterator<Item = i32>>" }
    /// }
    /// ```
    /// The `ty` field is agnostic of the client's generic arguments while the
    /// `args` field captures everything from the client's side. Note that we
    /// guarantee that `decomp.ty.params.len() == decomp.args.len()`.
    ///
    /// To recursively encode the struct itself, one should walk the
    /// `decomp.ty.specifics` and call `RustFieldData::decompose` with
    /// `decomp.ty.params`.
    ///
    /// To figure out which casts are required from the client side (e.g. when
    /// unfolding), one should walk the `decomp.ty.specifics` and call
    /// `RustFieldData::decompose_compare_normalize` with `decomp.ty.params`
    /// and `decomp.args`.
    pub fn from_ty(ty: ty::Ty<'tcx>, context: impl Into<GParams<'tcx>>) -> Self {
        TyData::<'tcx, RustTyDatas>::from_ty(ty, context.into())
    }

    /// Same as `from_ty` to get a `RustTyDecomposition` for use in encoding,
    /// but requires fewer arguments when the type is known to be primitive.
    pub fn from_prim_ty(ty: ty::Ty<'tcx>) -> Self {
        assert!(ty.is_primitive());
        TyData::<'tcx, RustTyDatas>::from_prim_ty(ty)
    }

    /// When you only have a `RustTy<'tcx>` but you want to use one of the
    /// type-use encoders.
    pub fn identity(ty: RustTy<'tcx>) -> Self {
        let args = GArgs::new(ty.params, ty.params.rust_params());
        Self::new(ty, args)
    }

    pub fn param() -> RustTy<'tcx> {
        let gty = TyData::<RustTyDatas>::args_from_tys([TySpecifics::new_param_ty(0)]);
        let data = RustTyData {
            name: symbol::Symbol::intern("Param"),
            params: GParams::empty_env(gty),
            special: RustTySpecial::None,
            sizedness: RustTySizedness::None,
            user_level: false,
            construct_deep_snapshot: false,
        };
        let specifics = TySpecifics::Param(RustParamData::Generic);
        TyData::<RustTyDatas>::new(data, specifics).alloc()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RustTyNormalized<'tcx> {
    pub param: RustTy<'tcx>,
    pub concrete: RustTyDecomposition<'tcx>,
}

/// A to-be decomposed Rust type. We need this since we cannot infinitely
/// decompose recursive datatypes (instead fields are left as `LazyRustTy` and
/// decomposed as needed when recursing).
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LazyRustTy<'tcx>(ty::Ty<'tcx>);

impl<'tcx> LazyRustTy<'tcx> {
    pub fn new(ty: ty::Ty<'tcx>) -> Self {
        Self(ty)
    }

    pub fn new_slice(tys: &'tcx [ty::Ty<'tcx>]) -> &'tcx [Self] {
        // SAFETY: `LazyRustTy` is `repr(transparent)` over `ty::Ty`
        let ptr = tys as *const [ty::Ty<'tcx>] as *const [Self];
        unsafe { &*ptr }
    }

    /// The (sized) type parameter at the given index. `decompose`d against a
    /// `GParams` that declares it, this yields a `Param` decomposition whose
    /// argument is that type variable. Used to make a builtin method generic
    /// over one of the reference's type parameters.
    ///
    /// You very likely do NOT want to use this: it's a hacky thing to make
    /// `MirBuiltinCastEnc` work.
    pub fn new_param_ty(index: u32) -> Self {
        Self::new(TySpecifics::new_param_ty(index))
    }

    /// Whether this is a shared reference `&T` (before any substitution).
    pub fn is_immref(&self) -> bool {
        matches!(self.0.kind(), ty::TyKind::Ref(_, _, ty::Mutability::Not))
    }

    /// The pointer metadata type of a pointer to this type.
    fn pointee_metadata(self) -> Self {
        vir::with_vcx(|vcx| {
            let metadata_did = vcx
                .tcx()
                .require_lang_item(LangItem::Metadata, prusti_rustc_interface::span::DUMMY_SP);
            Self::new(ty::Ty::new_projection(
                vcx.tcx(),
                ty::IsRigid::No,
                metadata_did,
                [self.0],
            ))
        })
    }
}

impl<'tcx> LazyRustTy<'tcx> {
    /// Decomposes the field's type into a `RustTyDecomposition` (to be used
    /// when recursing over the fields of a containing `RustTy` to construct
    /// e.g. a predicate - i.e. when the definition of the predicate is
    /// independent of the context/generic args).
    /// The passed `params` should be those of the containing `RustTy::params`.
    ///
    /// For example a `Foo<i32>` with definition `struct Foo<T>(T);`, then
    /// decomposing the field of the struct would yield `TySpecifics::Param`
    /// with arguments `<T>` (i.e. the `i32` from the context is lost).
    pub fn decompose(&self, params: GParams<'tcx>) -> RustTyDecomposition<'tcx> {
        RustTyDecomposition::from_ty(self.0, params)
    }

    /// Decomposes the field's type into a `RustTyDecomposition` (to be used
    /// when recursing over the fields of a containing `RustTy`
    /// non-transparently, e.g. when predicates of fields should be added
    /// directly to a method itself).
    /// The passed `args` should be those of the containing `RustTyDecomposition::args`.
    pub fn decompose_context(
        &self,
        params: GParams<'tcx>,
        args: GArgs<'tcx>,
    ) -> RustTyDecomposition<'tcx> {
        let mut decomp = self.decompose(params);
        decomp.args = decomp.args.substitute(args);
        decomp
    }

    /// Decomposes the field's type into a `RustTyDecomposition` (to be used
    /// when recursing over the fields of a containing `RustTy`).
    /// The passed `args` should be those of the containing `RustTyDecomposition::args`.
    ///
    /// This differs from `Self::decompose` in that it substitutes the `args`
    /// removing definitional generics. For example a `Foo<i32>` with definition
    /// `struct Foo<T>(T);` would yield `i32` instead of `T` when called on the
    /// field of `Foo`.
    pub fn decompose_normalize(&self, args: GArgs<'tcx>) -> RustTyDecomposition<'tcx> {
        RustTyDecomposition::from_ty(args.normalize(self.0), args.context())
    }

    /// Similarly to `Self::decompose`, this decomposes the fields type.
    /// However, it tries to normalize the type first and only returns a
    /// decomposition if the type was a `TySpecifics::Param` and is now a
    /// concrete type. For example, when called on the `field: I::Item` of the
    /// following example:
    /// ```no_run
    /// struct MyStruct<I: Iterator> {
    ///     field: I::Item
    /// }
    /// fn foo<T: Iterator<Item = i32>>(x: MyStruct<T>) { ... }
    /// ```
    /// For which the initial decomposition of the argument `MyStruct<T>` was
    /// ```no_run
    /// let decomp = RustTyDecomposition {
    ///     ty: TyData { params: "<I: Iterator>", specifics: "MyStruct(I::Item)" }
    ///     args: GArgs { args: "<T>", context: "<T: Iterator<Item = i32>>" }
    /// };
    /// // one would call
    /// let field = decomp.ty.specifics.expect_struct().fields[0];
    /// let decomp_field = field.decompose_compare_normalize(decomp.ty.params, decomp.args)
    /// // where `decomp_field` would be
    /// Some(RustTyDecomposition {
    ///     ty: TyData { params: "", specifics: "i32" }
    ///     args: GArgs { args: "", context: "<T: Iterator<Item = i32>>" }
    /// });
    /// ```
    pub fn decompose_compare_normalize(
        &self,
        params: GParams<'tcx>,
        args: GArgs<'tcx>,
    ) -> Option<RustTyNormalized<'tcx>> {
        let param = self.decompose(params).ty;
        let TySpecifics::Param(..) = &param.specifics else {
            return None;
        };
        let concrete = self.decompose_normalize(args);
        if let TySpecifics::Param(..) = &concrete.ty.specifics {
            None
        } else {
            Some(RustTyNormalized { param, concrete })
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RustTyDatas;

impl<'tcx> TyDatas<'tcx> for RustTyDatas {
    type TyData = RustTyData<'tcx>;
    type PrimitiveData = ty::Ty<'tcx>;
    type ParamData = RustParamData;
    type ArrayData = LazyRustTy<'tcx>;
    type ImmRefData = RefData<'tcx>;
    type MutRefData = RefData<'tcx>;
    /// Raw pointers reuse the reference `RefData` (metadata + pointee), but are
    /// encoded conservatively as their own `Raw` kind: the snapshot exposes the
    /// address and pointer metadata without reasoning about the pointee.
    type RawData = RefData<'tcx>;
    type StructData = ();
    type FieldData = RustFieldData<'tcx>;
    type EnumData = RustEnumData<'tcx>;
    type VariantData = RustVariantData;
    type BuiltinData = RustBuiltinData<'tcx>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RustBuiltinData<'tcx> {
    Int,
    Real,
    Set(LazyRustTy<'tcx>),
    Multiset(LazyRustTy<'tcx>),
    Seq(LazyRustTy<'tcx>),
    Map(LazyRustTy<'tcx>, LazyRustTy<'tcx>),
}

/// An internal representation of a `ty::Ty`. Contains all that we care about
/// for encoding types, does not include any of the type arguments (i.e. drops
/// the `<i32>` part of `MyStruct<i32>`).
pub type RustTy<'tcx> = Ty<'tcx, RustTyDatas>;
pub type RustOpaque<'tcx> = <RustTyDatas as TyDatas<'tcx>>::OpaqueData;
pub type RustParam<'tcx> = <RustTyDatas as TyDatas<'tcx>>::ParamData;
pub type RustPrimitive<'tcx> = <RustTyDatas as TyDatas<'tcx>>::PrimitiveData;
pub type RustImmRef<'tcx> = <RustTyDatas as TyDatas<'tcx>>::ImmRefData;
pub type RustMutRef<'tcx> = <RustTyDatas as TyDatas<'tcx>>::MutRefData;
pub type RustRaw<'tcx> = <RustTyDatas as TyDatas<'tcx>>::RawData;
pub type RustBuiltin<'tcx> = <RustTyDatas as TyDatas<'tcx>>::BuiltinData;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RustTyData<'tcx> {
    pub name: symbol::Symbol,
    pub params: GParams<'tcx>,
    pub special: RustTySpecial,
    pub sizedness: RustTySizedness<'tcx>,
    /// Whether this encodes something the user writes rather than something
    /// rustc or the encoding adds, which the simplifier may fold away (see
    /// `add_user_adt`).
    pub user_level: bool,
    pub construct_deep_snapshot: bool,
}

/// Which of the sizedness traits (`Sized`, `MetaSized`, `PointeeSized`) the
/// constructor's instances implement. These traits have no impls, so their
/// facts are encoded per constructor instead (see `BuiltinImplEnc`). Mirrors
/// `Ty::has_trivial_sizedness`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RustTySizedness<'tcx> {
    /// Not a type constructor (a type parameter or projection).
    None,
    /// `Sized` and `MetaSized` exactly when the respective tail type, over
    /// the constructor's parameters, is; unconditionally if there is none.
    Sized {
        sized_if: Option<ty::Ty<'tcx>>,
        meta_sized_if: Option<ty::Ty<'tcx>>,
    },
    /// `MetaSized` but not `Sized`: `str`, slices and trait objects.
    MetaSized,
    /// Only `PointeeSized`: extern types.
    PointeeSized,
}

impl<'tcx> RustTySizedness<'tcx> {
    fn from_ty(ty: ty::Ty<'tcx>) -> Self {
        let tail = |kind| match *ty.kind() {
            ty::TyKind::Adt(adt, _) => vir::with_vcx(|vcx| {
                adt.sizedness_constraint(vcx.tcx(), kind)
                    .map(ty::EarlyBinder::instantiate_identity)
                    .map(ty::Unnormalized::skip_normalization)
            }),
            ty::TyKind::Tuple(tys) => tys
                .len()
                .checked_sub(1)
                .map(|last| TySpecifics::new_param_ty(last as u32)),
            _ => None,
        };
        match ty.kind() {
            ty::TyKind::Param(_) | ty::TyKind::Alias(..) => Self::None,
            ty::TyKind::Str | ty::TyKind::Slice(_) | ty::TyKind::Dynamic(..) => Self::MetaSized,
            ty::TyKind::Foreign(_) => Self::PointeeSized,
            _ => Self::Sized {
                sized_if: tail(ty::SizedTraitKind::Sized),
                meta_sized_if: tail(ty::SizedTraitKind::MetaSized),
            },
        }
    }
}

/// Marks types with extra hardcoded treatment on top of their regular encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RustTySpecial {
    None,
    /// `alloc::boxed::Box`: its snapshot also carries the value of the boxed
    /// `T` and its predicate permission to it (see the structlike encoder).
    Box,
}

impl<'tcx> RustTyData<'tcx> {
    pub fn name(&self) -> &str {
        self.name.as_str()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RefData<'tcx> {
    /// Will always be a `LazyRustTy::pointee_metadata` (`TyKind::Alias`).
    pub metadata: LazyRustTy<'tcx>,
    /// Will always be `ParamTy { index: 1, .. }`, the concrete type can be
    /// found in the `args` of the containing `RustTyDecomposition`.
    pub referent: LazyRustTy<'tcx>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RustFieldData<'tcx> {
    pub name: symbol::Symbol,
    pub fid: abi::FieldIdx,
    ty: LazyRustTy<'tcx>,
    pub address: RustFieldAddress,
}

/// How the address of a field is obtained from that of the containing struct.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RustFieldAddress {
    /// A constant offset: a pure function of the struct's `Ref`.
    Constant,
    /// Stored in the struct's value (the value of a `Box`, at its pointer):
    /// only a function of the struct's snapshot.
    Dynamic,
}

impl<'tcx> RustFieldData<'tcx> {
    pub fn ty(self) -> LazyRustTy<'tcx> {
        self.ty
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RustVariantData {
    pub name: symbol::Symbol,
    pub vid: abi::VariantIdx,
    pub discr_val: u128,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RustEnumData<'tcx> {
    pub discr: ty::Ty<'tcx>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RustParamData {
    /// Represents actual type parameters.
    Generic,
    /// Represents a trait object (`dyn Trait`).
    Dyn,
}

// Internal methods

impl<'tcx> Deref for RustFieldData<'tcx> {
    type Target = LazyRustTy<'tcx>;
    fn deref(&self) -> &Self::Target {
        &self.ty
    }
}

impl<'tcx> TyData<'tcx, RustTyDatas> {
    pub fn ref_data(&self) -> Option<RefData<'tcx>> {
        match &self.specifics {
            TySpecifics::ImmRef(data) | TySpecifics::MutRef(data) | TySpecifics::Raw(data) => {
                Some(*data)
            }
            _ => None,
        }
    }

    /// The type of the value stored in a `Box` (its hardcoded last field, see
    /// `TySpecifics::from_adt`).
    pub fn box_value_ty(&self) -> LazyRustTy<'tcx> {
        assert_eq!(self.special, RustTySpecial::Box);
        self.expect_structlike().fields.last().unwrap().ty()
    }

    fn from_ty(ty: ty::Ty<'tcx>, context: GParams<'tcx>) -> RustTyDecomposition<'tcx> {
        // We normalize since we may be translating a type such as the field of
        // `struct MyStruct<T: Iterator<Item = i32>>(T::Item);` where `ty` is
        // `T::Item` and `context` is `<T: Iterator<Item = i32>>`. In this case
        // we want to encode the struct as if it had an `i32` field (without any
        // Param generics).
        let ty = context.normalize(ty);

        let name = Self::ty_name(ty);
        let (params, args) = Self::identity_for_ty(ty);
        let args = GArgs::new(context, args);
        let specifics = TySpecifics::from_ty(ty);
        let data = RustTyData {
            name: symbol::Symbol::intern(&name),
            params,
            special: RustTySpecial::from_ty(ty),
            sizedness: RustTySizedness::from_ty(ty),
            user_level: match ty.kind() {
                ty::TyKind::Adt(adt, _) => !adt.is_box(),
                ty::TyKind::Array(..) | ty::TyKind::Slice(_) => true,
                _ => false,
            },
            construct_deep_snapshot: Self::construct_deep_snapshot(ty),
        };
        RustTyDecomposition::new(Self::new(data, specifics).alloc(), args)
    }

    /// Whether the deep snapshot of `ty` can differ from its shallow one, i.e.
    /// whether it can hold the value behind a mutable reference.
    fn construct_deep_snapshot(ty: ty::Ty<'tcx>) -> bool {
        let tcx = vir::with_vcx(|vcx| vcx.tcx());
        let ty::TyKind::Adt(adt, _) = ty.kind() else {
            return Self::ty_constructs_deep_snapshot(tcx, ty, &mut Vec::new());
        };
        // It only depends on the ADT's definition, so it is computed once per
        // ADT (only at the top level, where no ADT was already being looked
        // at).
        if let Some(cached) =
            ADT_CONSTRUCTS_DEEP_SNAPSHOT.with_borrow(|c| c.get(&adt.did()).copied())
        {
            return cached;
        }
        let result = Self::adt_constructs_deep_snapshot(tcx, ty, *adt, &mut Vec::new());
        ADT_CONSTRUCTS_DEEP_SNAPSHOT.with_borrow_mut(|c| c.insert(adt.did(), result));
        result
    }

    /// See `construct_deep_snapshot`. `visited` are the ADTs already being
    /// looked at.
    fn ty_constructs_deep_snapshot(
        tcx: ty::TyCtxt<'tcx>,
        ty: ty::Ty<'tcx>,
        visited: &mut Vec<DefId>,
    ) -> bool {
        match ty.kind() {
            ty::TyKind::Ref(_, _, ty::Mutability::Mut) => true,
            ty::TyKind::Adt(adt, _) => Self::adt_constructs_deep_snapshot(tcx, ty, *adt, visited),
            _ => false,
        }
    }

    /// An ADT is encoded once over its generic parameters, whose snapshots
    /// are shallow, so only its fields of other types can hold the value
    /// behind a mutable reference.
    fn adt_constructs_deep_snapshot(
        tcx: ty::TyCtxt<'tcx>,
        ty: ty::Ty<'tcx>,
        adt: ty::AdtDef<'tcx>,
        visited: &mut Vec<DefId>,
    ) -> bool {
        // An opaque type's predicate abstracts everything it owns, including
        // the referents of its mutable references (it has no indirect
        // predicates), so its snapshot already is the deep one.
        if TySpecifics::is_opaque_adt(tcx, ty, adt) || visited.contains(&adt.did()) {
            return false;
        }
        visited.push(adt.did());
        // The permissions to the referents are those of the type's lifetimes
        // (see `PredicateBuilder::indirect_deep_pres`).
        let has_lifetime = tcx
            .generics_of(adt.did())
            .own_params
            .iter()
            .any(|param| matches!(param.kind, ty::GenericParamDefKind::Lifetime));
        let identity = ty::GenericArgs::identity_for_item(tcx, adt.did());
        has_lifetime
            && adt.all_fields().any(|field| {
                let field_ty = field.ty(tcx, identity).skip_normalization();
                Self::ty_constructs_deep_snapshot(tcx, field_ty, visited)
            })
    }

    fn from_prim_ty(ty: ty::Ty<'tcx>) -> RustTyDecomposition<'tcx> {
        let name = Self::prim_ty_name(ty);
        let (params, args) = Self::identity_for_prim_ty(ty);
        let args = GArgs::new(params, args);
        let data = RustTyData {
            name: symbol::Symbol::intern(&name),
            params,
            special: RustTySpecial::None,
            sizedness: RustTySizedness::from_ty(ty),
            user_level: false,
            construct_deep_snapshot: false,
        };
        let specifics = TySpecifics::from_prim_ty(ty);
        RustTyDecomposition::new(Self::new(data, specifics).alloc(), args)
    }

    fn ty_name(ty: ty::Ty<'tcx>) -> String {
        let def_id_name = |def_id| {
            vir::with_vcx(|vcx| {
                vir::ViperIdent::from_def_id(vcx, def_id)
                    .to_str()
                    .to_owned()
            })
        };
        match ty.kind() {
            _ if ty.is_primitive() => Self::prim_ty_name(ty),
            ty::TyKind::Str => String::from("Str"),
            ty::TyKind::Adt(adt, _) => def_id_name(adt.did()),
            ty::TyKind::Tuple(params) => format!("{}_Tuple", params.len()),
            ty::TyKind::Never => String::from("Never"),
            ty::TyKind::Ref(_, _, ty::Mutability::Not) => String::from("Ref_immutable"),
            ty::TyKind::Ref(_, _, ty::Mutability::Mut) => String::from("Ref_mutable"),
            ty::TyKind::RawPtr(_, ty::Mutability::Not) => String::from("RawPtr_immutable"),
            ty::TyKind::RawPtr(_, ty::Mutability::Mut) => String::from("RawPtr_mutable"),
            ty::TyKind::Param(_) | ty::TyKind::Alias(..) => String::from("Param"),
            ty::TyKind::Closure(def_id, _) => def_id_name(*def_id),
            ty::TyKind::FnPtr(..) => String::from("FnPtr"),
            ty::TyKind::Array(..) => String::from("Array"),
            ty::TyKind::Slice(..) => String::from("Slice"),
            ty::TyKind::Dynamic(..) => String::from("Dyn"),
            // A tuple struct's constructor has the same def path as the struct.
            ty::TyKind::FnDef(def_id, _) => format!("FnDef_{}", def_id_name(*def_id)),
            ty::TyKind::Foreign(def_id) => def_id_name(*def_id),
            ty::TyKind::Pat(ty, _) => Self::ty_name(*ty),
            other => unimplemented!("ty_name for {:?}", other),
        }
    }

    fn prim_ty_name(ty: ty::Ty<'tcx>) -> String {
        assert!(ty.is_primitive());
        match ty.kind() {
            ty::TyKind::Bool => String::from("Bool"),
            ty::TyKind::Char => String::from("Char"),
            ty::TyKind::Int(kind) => format!("Int_{}", kind.name_str()),
            ty::TyKind::Uint(kind) => format!("UInt_{}", kind.name_str()),
            ty::TyKind::Float(kind) => format!("Float_{}", kind.name_str()),
            _ => unreachable!(),
        }
    }

    /// For the ty `MyStruct<i32>` (with defn
    /// `struct MyStruct<T: Iterator<Item = i32>> { ... }`), returns
    /// `([<T: Iterator<Item = i32>>], [i32])`.
    pub(super) fn identity_for_ty(ty: ty::Ty<'tcx>) -> (GParams<'tcx>, ty::GenericArgsRef<'tcx>) {
        let (params, args) = match *ty.kind() {
            _ if ty.is_primitive() => return Self::identity_for_prim_ty(ty),
            ty::TyKind::Adt(adt, args) => (GParams::from(adt.did()), args),
            ty::TyKind::Tuple(tys) => {
                let gtys = (0..tys.len()).map(|idx| TySpecifics::new_param_ty(idx as u32));
                (
                    GParams::empty_env(Self::args_from_tys(gtys)),
                    Self::args_from_tys(tys),
                )
            }
            ty::TyKind::Array(ty, cst) => vir::with_vcx(|vcx| {
                let gcst = TySpecifics::new_param_const(0).into();
                let gty = TySpecifics::new_param_ty(1).into();
                let gparams = Self::args_from_generics([gcst, gty]);
                let predicate =
                    vcx.tcx()
                        .mk_predicate(ty::Binder::dummy(ty::PredicateKind::Clause(
                            ty::ClauseKind::ConstArgHasType(
                                gcst.expect_const(),
                                vcx.tcx().types.usize,
                            ),
                        )));
                let param_env =
                    ty::ParamEnv::new(vcx.tcx().mk_clauses(&[predicate.expect_clause()]));
                (
                    GParams::new(gparams, param_env),
                    Self::args_from_generics([cst.into(), ty.into()]),
                )
            }),
            ty::TyKind::Slice(ty) => {
                let gty = Self::args_from_tys([TySpecifics::new_param_ty(0)]);
                (GParams::empty_env(gty), Self::args_from_tys([ty]))
            }
            ty::TyKind::RawPtr(pointee, _) => {
                // Like a reference, a raw pointer's pointer-metadata type is
                // derived from the pointee via `<pointee as Pointee>::Metadata`
                // (see `RefData` below), so it has a single generic: the pointee.
                let pointee_ty = TySpecifics::new_param_ty(0).into();
                let gty = Self::args_from_generics([pointee_ty]);
                (
                    GParams::empty_env(gty),
                    Self::args_from_generics([pointee.into()]),
                )
            }
            ty::TyKind::Ref(region, inner, _) => {
                // The pointer-metadata type is derived from the referent (see
                // `RefData` below and `LazyRustTy::pointee_metadata`), so a
                // reference has just two generics: the lifetime and the referent.
                // TODO: what lifetime should we use here?
                let param_region = vir::with_vcx(|vcx| vcx.tcx().lifetimes.re_erased.into());
                let param_ty = TySpecifics::new_param_ty(1).into();
                let gty = Self::args_from_generics([param_region, param_ty]);
                (
                    GParams::empty_env(gty),
                    Self::args_from_generics([region.into(), inner.into()]),
                )
            }
            ty::TyKind::Alias(..) | ty::TyKind::Param(_) => {
                let gty = Self::args_from_tys([TySpecifics::new_param_ty(0)]);
                (GParams::empty_env(gty), Self::args_from_tys([ty]))
            }
            ty::TyKind::Closure(did, args) => vir::with_vcx(|vcx| {
                let args = vcx.tcx().mk_args(args.as_closure().parent_args());
                (GParams::from(did), args)
            }),
            ty::TyKind::FnDef(did, args) => (GParams::from(did), args.skip_binder()),
            ty::TyKind::Pat(ty, _) => Self::identity_for_ty(ty),
            ty::TyKind::Never
            | ty::TyKind::Str
            | ty::TyKind::FnPtr(..)
            | ty::TyKind::Dynamic(..)
            | ty::TyKind::Foreign(_) => (GParams::empty(), ty::GenericArgs::empty()),
            _ => todo!("instantiate_identity_for_type for {:?}", ty),
        };
        params.check(args);
        (params, args)
    }

    fn identity_for_prim_ty(ty: ty::Ty<'tcx>) -> (GParams<'tcx>, ty::GenericArgsRef<'tcx>) {
        assert!(ty.is_primitive());
        (GParams::empty(), ty::GenericArgs::empty())
    }

    fn args_from_tys(tys: impl IntoIterator<Item = ty::Ty<'tcx>>) -> ty::GenericArgsRef<'tcx> {
        Self::args_from_generics(tys.into_iter().map(ty::GenericArg::from))
    }

    fn args_from_generics(
        tys: impl IntoIterator<Item = ty::GenericArg<'tcx>>,
    ) -> ty::GenericArgsRef<'tcx> {
        vir::with_vcx(|vcx| vcx.tcx().mk_args_from_iter(tys.into_iter()))
    }
}

/// For a `RustTy` zipped with another (encoded) type data.
impl<'tcx, D: TyDatas<'tcx>> TyData<'tcx, (RustTyDatas, D)> {
    pub fn box_metadata_ty(&self) -> LazyRustTy<'tcx> {
        assert_eq!(self.0.special, RustTySpecial::Box);
        let box_value_ty = self.expect_structlike().fields.last().unwrap().0.ty();
        box_value_ty.pointee_metadata()
    }

    /// The type of the `Unique` pointer of a `Box` (its first field).
    pub fn box_unique_ty(&self) -> LazyRustTy<'tcx> {
        assert_eq!(self.0.special, RustTySpecial::Box);
        self.expect_structlike().fields[0].0.ty()
    }

    /// The type of the allocator of a `Box` (its second field).
    pub fn box_alloc_ty(&self) -> LazyRustTy<'tcx> {
        assert_eq!(self.0.special, RustTySpecial::Box);
        self.expect_structlike().fields[1].0.ty()
    }
}

impl RustTySpecial {
    fn from_ty(ty: ty::Ty<'_>) -> Self {
        match ty.kind() {
            ty::TyKind::Adt(adt, _) if adt.is_box() => RustTySpecial::Box,
            _ => RustTySpecial::None,
        }
    }
}

impl<'tcx> TySpecifics<'tcx, RustTyDatas> {
    fn from_ty(ty: ty::Ty<'tcx>) -> Self {
        if ty.is_primitive() {
            return Self::from_prim_ty(ty);
        }
        match ty.kind() {
            ty::TyKind::Adt(adt, _) => {
                let tcx = vir::with_vcx(|vcx| vcx.tcx());
                if Self::is_opaque_adt(tcx, ty, *adt) {
                    TySpecifics::mk_opaque(())
                } else {
                    Self::from_adt(*adt)
                }
            }
            ty::TyKind::Tuple(args) => {
                let fields = args
                    .iter()
                    .enumerate()
                    .map(|(i, _)| RustFieldData {
                        name: symbol::Symbol::intern(&format!("_{i}")),
                        fid: abi::FieldIdx::from_usize(i),
                        ty: LazyRustTy(Self::new_param_ty(i as u32)),
                        address: RustFieldAddress::Constant,
                    })
                    .collect::<Vec<_>>();
                TySpecifics::mk_structlike((), fields)
            }
            ty::TyKind::Array(_, _) => TySpecifics::ArrayLike(ArrayData {
                slice: false,
                data: LazyRustTy(Self::new_param_ty(1)),
            }),
            ty::TyKind::Slice(_) => TySpecifics::ArrayLike(ArrayData {
                slice: true,
                data: LazyRustTy(Self::new_param_ty(0)),
            }),
            ty::TyKind::Ref(_, _, mutability) => {
                // The referent is generic parameter 1; its pointer metadata is
                // derived as `<referent as Pointee>::Metadata` rather than being
                // a separate generic parameter.
                let referent = LazyRustTy(Self::new_param_ty(1));
                let data = RefData {
                    metadata: referent.pointee_metadata(),
                    referent,
                };
                match mutability {
                    ty::Mutability::Mut => TySpecifics::mk_mutref(data),
                    ty::Mutability::Not => TySpecifics::mk_immref(data),
                }
            }
            // Raw pointers get their own conservative `Raw` kind: we don't
            // reason about the pointee through them, but (like a reference) the
            // snapshot carries the address and pointer metadata so `PtrMetadata`
            // (e.g. a slice's length) can be read out. The pointee is generic
            // parameter 0; the metadata is derived from it as
            // `<pointee as Pointee>::Metadata`.
            ty::TyKind::RawPtr(..) => {
                let referent = LazyRustTy(Self::new_param_ty(0));
                TySpecifics::mk_raw(RefData {
                    metadata: referent.pointee_metadata(),
                    referent,
                })
            }
            ty::TyKind::Alias(..) | ty::TyKind::Param(_) => {
                TySpecifics::mk_param(RustParamData::Generic)
            }
            ty::TyKind::Closure(did, _) => {
                // Like the fields of an ADT, the captures are taken from the
                // definition, in terms of the closure's own parameters. The
                // args of `ty` can be an instantiation of them, e.g. once an
                // opaque type returning the closure is revealed.
                let identity = vir::with_vcx(|vcx| {
                    vcx.tcx()
                        .type_of(*did)
                        .instantiate_identity()
                        .skip_normalization()
                });
                let ty::TyKind::Closure(_, identity_args) = identity.kind() else {
                    unreachable!("the type of a closure is {identity:?}")
                };
                let captured = identity_args.as_closure().upvar_tys();
                let fields = vir::with_vcx(|vcx| {
                    captured
                        .iter()
                        .enumerate()
                        .map(|(i, ty)| RustFieldData {
                            name: symbol::Symbol::intern(&format!("c{i}")),
                            fid: abi::FieldIdx::from_usize(i),
                            ty: LazyRustTy(vcx.tcx().erase_and_anonymize_regions(ty)),
                            address: RustFieldAddress::Constant,
                        })
                        .collect::<Vec<_>>()
                });
                TySpecifics::mk_structlike((), fields)
            }
            ty::TyKind::Never => {
                let data = vir::with_vcx(|vcx| RustEnumData {
                    discr: vcx.tcx().types.isize,
                });
                TySpecifics::mk_enumlike(data, Vec::new())
            }
            // TODO: add str support
            ty::TyKind::Str => TySpecifics::mk_opaque(()),
            // TODO: give dyn Trait a type witness parameter (the concrete type behind the
            // pointer), enabling virtual dispatch and distinguishing dyn TraitA from dyn TraitB.
            ty::TyKind::Dynamic(..) => TySpecifics::mk_param(RustParamData::Dyn),
            // TODO: encode the pattern as narrowed bounds on the base type, so that e.g.
            // the `u32 is 1..` inside a `NonZeroU32` is known to be non-zero. Doing so
            // also needs a `ty_name` that distinguishes the pattern from its base type,
            // since the name and the specifics together are the interning key.
            ty::TyKind::Pat(ty, _) => Self::from_ty(*ty),
            _ => TySpecifics::mk_opaque(()),
        }
    }

    fn from_prim_ty(ty: ty::Ty<'tcx>) -> Self {
        assert!(ty.is_primitive());
        TySpecifics::mk_primitive(ty)
    }

    /// Whether the ADT `ty` (of definition `adt`) is encoded as an opaque type.
    fn is_opaque_adt(tcx: ty::TyCtxt<'tcx>, ty: ty::Ty<'tcx>, adt: ty::AdtDef<'tcx>) -> bool {
        // `DynMetadata<dyn Trait>` is the metadata of a `&dyn`/`*dyn`
        // wide pointer. We never reason about vtable contents, so encode it
        // as an opaque snapshot rather than recursing into its `Foreign`
        // `VTable` field (which has no `ty_name`).
        crate::encoders::is_type_trusted(ty)
            || tcx.lang_items().get(LangItem::DynMetadata) == Some(adt.did())
            || adt.is_union() // TODO: Add Union support
    }

    /// The specifics of an ADT that is not opaque (see `is_opaque_adt`).
    fn from_adt(adt: ty::AdtDef<'tcx>) -> Self {
        if vir::with_vcx(|vcx| EnvQuery::new(vcx.tcx()).is_adt_in_crate(adt, "prusti_contracts")) {
            match adt.non_enum_variant().name.to_string().as_str() {
                "Int" => Self::Builtin(RustBuiltinData::Int),
                "Real" => Self::Builtin(RustBuiltinData::Real),
                "Set" => Self::Builtin(RustBuiltinData::Set(LazyRustTy(Self::new_param_ty(0)))),
                "Multiset" => {
                    Self::Builtin(RustBuiltinData::Multiset(LazyRustTy(Self::new_param_ty(0))))
                }
                "Seq" => Self::Builtin(RustBuiltinData::Seq(LazyRustTy(Self::new_param_ty(0)))),
                "Map" => Self::Builtin(RustBuiltinData::Map(
                    LazyRustTy(Self::new_param_ty(0)),
                    LazyRustTy(Self::new_param_ty(1)),
                )),
                // `Ghost<T>` is encoded as if it were `struct Ghost<T>(T)`:
                // the snapshot wraps the value of `T`.
                "Ghost" => {
                    let fields = vec![RustFieldData {
                        name: symbol::Symbol::intern("val"),
                        fid: abi::FieldIdx::from_usize(0),
                        ty: LazyRustTy(Self::new_param_ty(0)),
                        address: RustFieldAddress::Constant,
                    }];
                    TySpecifics::mk_structlike((), fields)
                }
                // TODO: support other builtins (e.g. `Seq`, `Map`, `Set`, etc.)
                s => todo!("Unimplemented builtin {s}"),
            }
        } else {
            match adt.adt_kind() {
                ty::AdtKind::Struct => {
                    let mut data = Self::from_struct(adt.non_enum_variant());
                    if adt.is_box() {
                        // The hardcoded value slot for the boxed `T` is
                        // appended as a regular field; only its (heap-dependent)
                        // field accessor and the pointer metadata are
                        // special-cased (see the structlike encoder).
                        data.fields.push(RustFieldData {
                            name: symbol::Symbol::intern("value"),
                            fid: abi::FieldIdx::from_usize(data.fields.len()),
                            ty: LazyRustTy(Self::new_param_ty(0)),
                            address: RustFieldAddress::Dynamic,
                        });
                    }
                    Self::StructLike(data)
                }
                ty::AdtKind::Enum => {
                    let data = Self::from_enum(adt);
                    Self::EnumLike(data)
                }
                ty::AdtKind::Union => unreachable!("unions are opaque"),
            }
        }
    }

    fn from_struct(variant: &ty::VariantDef) -> StructData<'tcx, RustTyDatas> {
        let fields = Self::from_fields(&variant.fields);
        StructData::new((), fields)
    }

    fn from_enum(adt: ty::AdtDef<'tcx>) -> EnumData<'tcx, RustTyDatas> {
        vir::with_vcx(|vcx| {
            use ty::util::IntTypeExt;
            let discr = adt.repr().discr_type().to_ty(vcx.tcx());
            let data = RustEnumData { discr };
            let variants = adt
                .discriminants(vcx.tcx())
                .map(|(vid, discr)| {
                    let variant = adt.variant(vid);
                    let fields = Self::from_fields(&variant.fields);
                    VariantData::new(
                        RustVariantData {
                            name: variant.name,
                            vid,
                            discr_val: discr.val,
                        },
                        StructData::new((), fields),
                    )
                })
                .collect::<Vec<_>>();
            EnumData::new(data, variants)
        })
    }

    fn from_fields(
        fields: &index::IndexVec<abi::FieldIdx, ty::FieldDef>,
    ) -> Vec<RustFieldData<'tcx>> {
        fields
            .iter_enumerated()
            .map(|(fid, field)| {
                let ty = vir::with_vcx(|vcx| vcx.tcx().type_of(field.did).instantiate_identity());
                RustFieldData {
                    name: field.name,
                    fid,
                    ty: LazyRustTy(ty.skip_normalization()),
                    address: RustFieldAddress::Constant,
                }
            })
            .collect::<Vec<_>>()
    }

    fn new_param_ty(index: u32) -> ty::Ty<'tcx> {
        let name = match index {
            0 => symbol::Symbol::intern("T"),
            1 => symbol::Symbol::intern("U"),
            2 => symbol::Symbol::intern("V"),
            other => symbol::Symbol::intern(&format!("T{other}")),
        };
        vir::with_vcx(|vcx| ty::Ty::new_param(vcx.tcx(), index, name))
    }

    fn new_param_const(index: u32) -> ty::Const<'tcx> {
        let name = match index {
            0 => symbol::Symbol::intern("M"),
            1 => symbol::Symbol::intern("N"),
            other => symbol::Symbol::intern(&format!("N{other}")),
        };
        let param = ty::ParamConst { index, name };
        vir::with_vcx(|vcx| ty::Const::new_param(vcx.tcx(), param))
    }
}
