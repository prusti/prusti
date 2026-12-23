use pcg::pcg::BodyWithBorrowckFacts;
use prusti_rustc_interface::{
    macros::{TyDecodable, TyEncodable},
    middle::{
        mir,
        ty::{self, GenericArgsRef, TyCtxt, TypingEnv},
    },
    span::def_id::{DefId, LocalDefId},
};
use rustc_hash::FxHashMap;
use std::{
    cell::{RefCell, RefMut},
    collections::hash_map::Entry,
    rc::Rc,
};

use crate::environment::mir_storage;

/// Stores any possible MIR body (from the compiler) that
/// Prusti might want to work with. Cheap to clone
#[derive(Clone, TyEncodable, TyDecodable)]
pub struct MirBody<'tcx>(Rc<mir::Body<'tcx>>);
impl<'tcx> MirBody<'tcx> {
    pub fn body(&self) -> Rc<mir::Body<'tcx>> {
        self.0.clone()
    }
}
impl<'tcx> std::ops::Deref for MirBody<'tcx> {
    type Target = mir::Body<'tcx>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Bodies which need not be synched across crates and so can be
/// loaded dynamically as needed during encoding.
type DynamicallyLoadedBodies<T> = RefCell<FxHashMap<LocalDefId, T>>;
/// Bodies which must be exported across crates and thus must be
/// loaded prior to exporting (which happens before encoding).
struct PreLoadedBodies<'tcx> {
    local: FxHashMap<LocalDefId, MirBody<'tcx>>,
    external: FxHashMap<DefId, MirBody<'tcx>>,
}
impl<'tcx> PreLoadedBodies<'tcx> {
    fn new() -> Self {
        Self {
            local: Default::default(),
            external: Default::default(),
        }
    }
    fn get(&self, def_id: DefId) -> Option<MirBody<'tcx>> {
        if let Some(def_id) = def_id.as_local() {
            self.local.get(&def_id).cloned()
        } else {
            self.external.get(&def_id).cloned()
        }
    }
    // For debugging use this rather than simply unwrap
    fn expect(&self, def_id: DefId) -> MirBody<'tcx> {
        let res = self.get(def_id);
        if let Some(def_id) = def_id.as_local() {
            res.unwrap_or_else(|| panic!("Local body of `{def_id:?}` was not loaded!"))
        } else {
            res.unwrap_or_else(|| panic!("External body of `{def_id:?}` was not imported!"))
        }
    }
}

/// Key of a body instantiated for an encoding, consisting of:
///
/// - the `DefId` of the body,
/// - the substitutions applied to it, and
/// - the `DefId` of the context the body is encoded in (its caller).
///
/// The context is important as it determines the `ParamEnv`, from which we
/// can resolve projection types (e.g. `<T as Foo>::AT` might resolve to `i32`
/// if the `ParamEnv` of the context has `T: Foo<AT = i32>`).
///
/// Only specification and predicate bodies, and the closures of quantifiers
/// and `spec_block`s, are instantiated this way: they are encoded in the
/// context they are used in, at its arguments. So are promoted constants, but
/// their instantiated bodies are not stored. The other bodies are encoded
/// generically, i.e. at their identity arguments, and are taken as stored:
/// instantiating them would only normalize them, which the encoding of types
/// already does for the types it encodes.
type MonomorphKey<'tcx> = (DefId, GenericArgsRef<'tcx>, DefId);

/// Store for all the `mir::Body` which we've taken out of the compiler
/// or imported from external crates, all of which are indexed by DefId
pub struct EnvBody<'tcx> {
    tcx: TyCtxt<'tcx>,

    /// Local bodies taken out of `mir_storage`, which hands out each body only once.
    local_bodies: DynamicallyLoadedBodies<BodyWithBorrowckFacts<'tcx>>,
    /// Loop invariants, quantifiers and triggers in impure functions
    local_closures: DynamicallyLoadedBodies<MirBody<'tcx>>,

    pure_fns: PreLoadedBodies<'tcx>,
    predicates: PreLoadedBodies<'tcx>,
    specs: PreLoadedBodies<'tcx>,
    /// Quantifiers and triggers in predicates and specs
    closures: PreLoadedBodies<'tcx>,

    /// Specification, predicate and quantifier closure bodies instantiated for
    /// an encoding (see `MonomorphKey`).
    monomorphised_bodies: RefCell<FxHashMap<MonomorphKey<'tcx>, MirBody<'tcx>>>,
}

impl<'tcx> EnvBody<'tcx> {
    pub fn new(tcx: TyCtxt<'tcx>) -> Self {
        EnvBody {
            tcx,
            local_bodies: RefCell::new(FxHashMap::default()),
            local_closures: RefCell::new(FxHashMap::default()),
            pure_fns: PreLoadedBodies::new(),
            predicates: PreLoadedBodies::new(),
            specs: PreLoadedBodies::new(),
            closures: PreLoadedBodies::new(),
            monomorphised_bodies: RefCell::new(FxHashMap::default()),
        }
    }

    /// Get the local MIR body of `def_id` with its borrowck facts. Retrieves the body from
    /// global state, which was filled earlier by `mir_borrowck`. The regions of the body are
    /// inference variables of the borrow checker, which the facts refer to.
    fn load_local_mir_with_facts(
        tcx: TyCtxt<'tcx>,
        def_id: LocalDefId,
    ) -> BodyWithBorrowckFacts<'tcx> {
        // SAFETY: This is safe because we are feeding in the same `tcx`
        // that was used to store the data.
        let body_with_facts = unsafe { mir_storage::retrieve_mir_body(tcx, def_id) };

        BodyWithBorrowckFacts {
            input_facts: body_with_facts.input_facts,
            location_table: body_with_facts.location_table.map(Rc::new),
            body: body_with_facts.body,
            promoted: body_with_facts.promoted,
            borrow_set: body_with_facts.borrow_set.into(),
            region_inference_context: body_with_facts.region_inference_context.into(),
        }
    }

    /// Get the local MIR body of a spec, predicate, pure function or closure, with its
    /// regions erased. The regions of the stored body are inference variables of the borrow
    /// checker, which mean nothing without its facts. These bodies are kept without the
    /// facts, and all but the closures of impure functions are exported to other crates.
    fn load_local_mir(&self, def_id: LocalDefId) -> MirBody<'tcx> {
        let body = self.local_body(def_id).body.clone();
        MirBody(Rc::new(self.tcx.erase_and_anonymize_regions(body)))
    }

    /// The local body of `def_id` with its borrowck facts, taken from global state on first use.
    fn local_body(&self, def_id: LocalDefId) -> RefMut<'_, BodyWithBorrowckFacts<'tcx>> {
        RefMut::map(self.local_bodies.borrow_mut(), |bodies| {
            bodies
                .entry(def_id)
                .or_insert_with(|| Self::load_local_mir_with_facts(self.tcx, def_id))
        })
    }

    fn get_monomorphised(
        &self,
        def_id: DefId,
        substs: GenericArgsRef<'tcx>,
        caller_def_id: DefId,
    ) -> Option<MirBody<'tcx>> {
        self.monomorphised_bodies
            .borrow()
            .get(&(def_id, substs, caller_def_id))
            .cloned()
    }
    fn set_monomorphised(
        &self,
        def_id: DefId,
        substs: GenericArgsRef<'tcx>,
        caller_def_id: DefId,
        body: MirBody<'tcx>,
    ) -> MirBody<'tcx> {
        if let Entry::Vacant(v) =
            self.monomorphised_bodies
                .borrow_mut()
                .entry((def_id, substs, caller_def_id))
        {
            let typing_env = TypingEnv::post_analysis(self.tcx, caller_def_id);
            let monomorphised = self.tcx.instantiate_and_normalize_erasing_regions(
                substs,
                typing_env,
                ty::EarlyBinder::bind(self.tcx, (*body.0).clone()),
            );
            v.insert(MirBody(Rc::new(monomorphised))).clone()
        } else {
            unreachable!()
        }
    }

    /// Get the MIR body of a local impure function, without any substitutions.
    pub fn get_impure_fn_body_identity(&self, def_id: LocalDefId) -> MirBody<'tcx> {
        MirBody(Rc::new(self.local_body(def_id).body.clone()))
    }

    /// Get the MIR body of a local impure function, without any substitutions.
    pub fn get_impure_fn_body_with_facts(&self, def_id: LocalDefId) -> BodyWithBorrowckFacts<'tcx> {
        self.local_body(def_id).clone()
    }

    /// Get the MIR body of a closure (e.g. loop invariant, quantifier or
    /// trigger), as stored.
    fn get_closure_body_identity(&self, def_id: DefId) -> MirBody<'tcx> {
        if let Some(body) = self.closures.get(def_id) {
            return body;
        }
        let local_def_id = def_id.expect_local();
        let mut closures = self.local_closures.borrow_mut();
        closures
            .entry(local_def_id)
            .or_insert_with(|| self.load_local_mir(local_def_id))
            .clone()
    }

    /// Get the MIR body of a closure of a quantifier or `spec_block`,
    /// monomorphised with the given type substitutions. Such a closure is
    /// encoded as part of the expression that contains it, in the context of
    /// `caller_def_id`.
    pub fn get_closure_body(
        &self,
        def_id: DefId,
        substs: GenericArgsRef<'tcx>,
        caller_def_id: DefId,
    ) -> MirBody<'tcx> {
        if let Some(body) = self.get_monomorphised(def_id, substs, caller_def_id) {
            return body;
        }
        let body = self.get_closure_body_identity(def_id);
        self.set_monomorphised(def_id, substs, caller_def_id, body)
    }

    /// Get the MIR body of a local or external pure function, as stored: pure
    /// functions are encoded generically, so their bodies need no
    /// instantiation.
    pub fn get_pure_fn_body(&self, def_id: DefId) -> MirBody<'tcx> {
        self.pure_fns.expect(def_id)
    }

    /// Get the MIR body of a local or external expression (e.g. any spec or predicate),
    /// monomorphised with the given type substitutions.
    pub fn get_expression_body(
        &self,
        def_id: DefId,
        substs: GenericArgsRef<'tcx>,
        caller_def_id: DefId,
    ) -> MirBody<'tcx> {
        if let Some(body) = self.get_monomorphised(def_id, substs, caller_def_id) {
            return body;
        }
        let body = self
            .specs
            .get(def_id)
            .unwrap_or_else(|| self.predicates.expect(def_id));
        self.set_monomorphised(def_id, substs, caller_def_id, body)
    }

    /// Get the MIR body of a local or external spec (pres/posts/pledges/type-specs),
    /// as stored, for an encoding that takes it generically.
    pub fn get_spec_body_identity(&self, def_id: DefId) -> MirBody<'tcx> {
        self.specs.expect(def_id)
    }

    /// Get the MIR body of a local or external spec (pres/posts/pledges/type-specs),
    /// monomorphised with the given type substitutions.
    pub fn get_spec_body(
        &self,
        def_id: DefId,
        substs: GenericArgsRef<'tcx>,
        caller_def_id: DefId,
    ) -> MirBody<'tcx> {
        if let Some(body) = self.get_monomorphised(def_id, substs, caller_def_id) {
            return body;
        }
        let body = self.specs.expect(def_id);
        self.set_monomorphised(def_id, substs, caller_def_id, body)
    }

    /// Get the MIR body of a constant promoted out of the body of `def_id`,
    /// monomorphised with the given type substitutions. Like the closure of a
    /// quantifier, it is encoded as part of the expression that contains it,
    /// whose context `typing_env` belongs to.
    pub fn get_promoted_constant_body(
        &self,
        def_id: DefId,
        promoted: mir::Promoted,
        substs: GenericArgsRef<'tcx>,
        typing_env: TypingEnv<'tcx>,
    ) -> MirBody<'tcx> {
        let body = self.tcx.promoted_mir(def_id)[promoted].clone();
        let monomorphised = self.tcx.instantiate_and_normalize_erasing_regions(
            substs,
            typing_env,
            ty::EarlyBinder::bind(self.tcx, body),
        );
        MirBody(Rc::new(monomorphised))
    }

    /// Ensures that the MIR body of a local spec is cached. This must be called on all specs,
    /// prior to requesting their bodies with `get_spec_body` or `get_spec_body_identity`, or
    /// exporting with `CrossCrateBodies::from`!
    pub(crate) fn load_spec_body(&mut self, def_id: LocalDefId) {
        // The same `def_id` may be referenced twice, e.g. see fn `constrained_contract_inherits_posts` in
        // the `refinements-extend-base-attributes.rs` test case
        if self.specs.local.contains_key(&def_id) {
            return;
        }
        self.specs.local.insert(def_id, self.load_local_mir(def_id));
    }

    pub(crate) fn load_predicate_body(&mut self, def_id: LocalDefId) {
        assert!(!self.predicates.local.contains_key(&def_id));
        self.predicates
            .local
            .insert(def_id, self.load_local_mir(def_id));
    }

    pub(crate) fn load_pure_fn_body(&mut self, def_id: LocalDefId) {
        assert!(!self.pure_fns.local.contains_key(&def_id));
        let body = self.load_local_mir(def_id);
        self.pure_fns.local.insert(def_id, body);
    }

    pub(crate) fn load_closure_body(&mut self, def_id: LocalDefId) {
        // Because specs can appear multiple times (see load_spec_body),
        // quantifiers in specs can too.
        if self.closures.local.contains_key(&def_id) {
            return;
        }
        self.closures
            .local
            .insert(def_id, self.load_local_mir(def_id));
    }

    /// Import non-local mir bodies of specs from cross-crate import.
    pub(crate) fn import_external_bodies(&mut self, bodies: CrossCrateBodies<'tcx>) {
        self.pure_fns.external.extend(bodies.pure_fns);
        self.predicates.external.extend(bodies.predicates);
        self.specs.external.extend(bodies.specs);
        self.closures.external.extend(bodies.closures);
    }
}

#[derive(TyEncodable, TyDecodable)]
pub(crate) struct CrossCrateBodies<'tcx> {
    pure_fns: FxHashMap<DefId, MirBody<'tcx>>,
    predicates: FxHashMap<DefId, MirBody<'tcx>>,
    specs: FxHashMap<DefId, MirBody<'tcx>>,
    closures: FxHashMap<DefId, MirBody<'tcx>>,
}

impl<'tcx> From<&EnvBody<'tcx>> for CrossCrateBodies<'tcx> {
    fn from(body: &EnvBody<'tcx>) -> Self {
        let clone_map = |map: &FxHashMap<LocalDefId, MirBody<'tcx>>| {
            map.iter()
                .map(|(id, b)| (id.to_def_id(), b.clone()))
                .collect()
        };
        CrossCrateBodies {
            pure_fns: clone_map(&body.pure_fns.local),
            predicates: clone_map(&body.predicates.local),
            specs: clone_map(&body.specs.local),
            closures: clone_map(&body.closures.local),
        }
    }
}
