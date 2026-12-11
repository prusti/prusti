//! Reads of places and updates of places.

use super::*;

impl<'vir: 'enc, 'enc> Enc<'vir, 'enc> {
    fn encode_place_element(
        &mut self,
        curr_ver: &Versions<'vir>,
        place_ty: mir::PlaceTy<'vir>,
        elem: mir::PlaceElem<'vir>,
        encoded_place: EncodedPlace<'vir>,
    ) -> EncodeResult<'vir, EncodedPlace<'vir>, MirPureEnc> {
        let e_ty = self.ty_use(place_ty.ty)?;
        Ok(match elem {
            mir::ProjectionElem::Deref => {
                assert!(place_ty.variant_index.is_none());
                match place_ty.ty.kind() {
                    TyKind::Adt(adt, _) if adt.is_box() => {
                        // The boxed value, its address and its pointer metadata
                        // are all read out of the snapshot.
                        let data = e_ty.expect_structlike();
                        let snap = encoded_place.snap.downcast_ty();
                        let val_expr = data.box_value_access(snap);
                        let place_ref = Some(data.box_address_access(snap));
                        let metadata = data.box_metadata_access(snap);
                        EncodedPlace::new(val_expr, place_ref).with_metadata(metadata)
                    }
                    TyKind::Ref(.., ty::Mutability::Not) => {
                        let e_ty = e_ty.expect_immref();
                        let snap = encoded_place.snap.downcast_ty();
                        let metadata = e_ty.metadata_access(snap);
                        let val_expr = e_ty.value_access(snap);
                        let ref_expr = e_ty.addr_access(snap);
                        EncodedPlace::new(val_expr, Some(ref_expr)).with_metadata(metadata)
                    }
                    TyKind::Ref(.., ty::Mutability::Mut) => {
                        let e_ty = e_ty.expect_mutref();
                        let snap = encoded_place.snap.downcast_ty();
                        let metadata = e_ty.metadata_access(snap);
                        let ref_expr = e_ty.deref_access(snap);
                        let val_expr = if self.impure_context {
                            // In the specification of an impure function, the
                            // value is the referent's *current* one (e.g. in a
                            // postcondition, `*x` is the final value even
                            // though `x` is bound to the old snapshot), so it
                            // is read from the heap.
                            let ty_task = RustTyDecomposition::from_ty(place_ty.ty, self.context);
                            crate::encoders::ty::use_impure::MutRefReferentRead::new(
                                self.deps, ty_task,
                            )?
                            .read(ref_expr)
                        } else if e_ty.is_shallow(snap) {
                            // E.g. a mutable reference read out of a type
                            // parameter's snapshot (such as a tuple's field),
                            // which is shallow.
                            // TODO: Enable deep snapshots of generic types
                            return Err(EncodeFullError::unsupported(
                                format!(
                                    "dereference of the mutable reference `{}` in pure code, \
                                     whose snapshot does not hold the value behind it (e.g. as \
                                     it is stored in a tuple, a field of generic type or \
                                     another reference, or as it is an argument of a trait \
                                     method's implementation whose type is a type parameter \
                                     in the trait, e.g. `Self`)",
                                    place_ty.ty
                                ),
                                vec![self.current_span()],
                            ));
                        } else {
                            // Elsewhere the value behind the mutable reference
                            // is part of its deep snapshot. (Reading the heap
                            // would not work in axioms.)
                            e_ty.value_access(snap)
                        };
                        EncodedPlace::new(val_expr, Some(ref_expr)).with_metadata(metadata)
                    }
                    TyKind::RawPtr(..) => {
                        return Err(EncodeFullError::unsupported(
                            format!("dereference of the raw pointer `{}`", place_ty.ty),
                            vec![self.current_span()],
                        ));
                    }
                    _ => unreachable!(),
                }
            }
            mir::ProjectionElem::Field(field_idx, _) => {
                if e_ty.specifics.is_opaque() {
                    return Err(unsupported_opaque(place_ty.ty, self.current_span()));
                }
                let variant = e_ty.expect_variant_opt(place_ty.variant_index);
                let proj = variant[field_idx];
                let proj_app = proj.read(encoded_place.snap.downcast_ty());
                let place_ref = encoded_place.place_ref.map(|pr| proj.field_ref(pr));
                let place = EncodedPlace::new(proj_app, place_ref);
                // Only the last field can be an unsized DST tail that shares the
                // containing value's pointer metadata; propagate it there, and
                // nowhere else (every other field is sized and thin).
                let is_last_field = field_idx.index() + 1 == variant.fields.len();
                match encoded_place.metadata {
                    Some(metadata) if is_last_field => place.with_metadata(metadata),
                    _ => place,
                }
            }
            mir::ProjectionElem::Index(idx) => {
                let proj = e_ty.expect_array();
                let idx = self
                    .encode_place_with_ref(curr_ver, mir::Place::from(idx).into())?
                    .snap
                    .downcast_ty();
                let proj_app = proj.index(encoded_place.snap.downcast_ty(), idx);
                let place_ref = encoded_place
                    .place_ref
                    .map(|pr| proj.ref_to_index_ref(pr, idx));
                EncodedPlace::new(proj_app, place_ref)
            }
            // `from_end` indexes from the runtime length of a slice; it is
            // always false for an array, whose statically known length lets
            // the compiler resolve the offset. Only the array form is
            // supported (a slice is matched behind a reference and its
            // length is not in the snapshot's type).
            mir::ProjectionElem::ConstantIndex {
                offset,
                from_end: false,
                ..
            } => {
                let proj = e_ty.expect_array();
                let idx = self.usize_const_snap(offset);
                let proj_app = proj.index(encoded_place.snap.downcast_ty(), idx);
                let place_ref = encoded_place
                    .place_ref
                    .map(|pr| proj.ref_to_index_ref(pr, idx));
                EncodedPlace::new(proj_app, place_ref)
            }
            mir::ProjectionElem::Downcast(..) => encoded_place,
            _ => {
                return Err(EncodeFullError::unsupported(
                    format!("projection `{elem:?}` in pure code"),
                    vec![self.current_span()],
                ));
            }
        })
    }

    /// The parts of a reference or raw pointer of type `ref_ty` to `place`:
    /// the snapshot of `place`, its address and the pointer metadata.
    pub(super) fn encode_borrowed_place(
        &mut self,
        curr_ver: &Versions<'vir>,
        place: Place<'vir>,
        ref_ty: ty::Ty<'vir>,
    ) -> EncodeResult<'vir, (ExprRet<'vir>, ExprRetRef<'vir>, ExprRet<'vir>), MirPureEnc> {
        let encoded_place = self.encode_place_with_ref(curr_ver, place)?;
        // A place behind a dereference has the address that the reference or
        // box holds. Any other place exists only in this expression; a
        // reference to it cannot leave pure code, and gets the address null.
        let place_ref = encoded_place
            .place_ref
            .unwrap_or_else(|| self.vcx.mk_null().lazy());
        let metadata = encoded_place
            .metadata
            .unwrap_or_else(|| self.expect_thin_ptr_metadata(ref_ty));
        Ok((encoded_place.snap, place_ref, metadata))
    }

    /// A read of `place` at the versions `curr_ver` of the locals, in the
    /// current modes: its snapshot, with the address and pointer metadata
    /// that the dereferences in `place` give it.
    pub(super) fn encode_place_with_ref(
        &mut self,
        curr_ver: &Versions<'vir>,
        place: Place<'vir>,
    ) -> EncodeResult<'vir, EncodedPlace<'vir>, MirPureEnc> {
        if self.captures.is_some() && place.local == ty::CAPTURE_STRUCT_LOCAL {
            return self.encode_capture_read(curr_ver, place);
        }

        let local = place.local;
        // The modes change only a read of an argument or the result (see
        // `Modes`).
        let modes = match self.body.local_kind(local) {
            mir::LocalKind::Arg | mir::LocalKind::ReturnPointer => self.modes,
            mir::LocalKind::Temp => Modes::empty(),
        };
        let snap = if modes.is_empty() {
            let version = curr_ver[&local];
            self.uses.read(local, version.index);
            self.mk_local_ex(version)
        } else {
            // A wrapper such as `old` only reinterprets the reads written
            // inside it, and a variable keeps its value under it, so a read
            // in a mode starts at the expression the body's inputs supply for
            // the local rather than at the variable the body binds to it.
            self.uses.read(local, 0);
            if modes.contains(Modes::OLD) {
                self.old_input(local)?
            } else {
                self.input(local)?
            }
        };
        let local_ty = mir::PlaceTy::from_ty(self.body.local_decls[local].ty);
        if self.stale_input(local, modes) {
            self.check_stale_read(local, local_ty, place.projection)?;
        }
        self.encode_projection(
            curr_ver,
            local_ty,
            EncodedPlace::new(snap, None),
            place.projection,
            modes,
        )
    }

    /// Whether the body's inputs supply `local`, read in `modes`, as its
    /// snapshot in another state than the one a specification encoded for a
    /// method's contract holds in (see `SpecState`): an argument outside of
    /// `old` in a postcondition or pledge, and the result in a pledge. The
    /// spec item of a postcondition or a pledge takes the result as its last
    /// argument.
    fn stale_input(&self, local: mir::Local, modes: Modes) -> bool {
        if self.body.local_kind(local) != mir::LocalKind::Arg {
            return false;
        }
        let is_result = local.as_usize() == self.body.arg_count;
        match self.spec_state {
            None | Some(SpecState::Pre) => false,
            Some(SpecState::Post) => !is_result && !modes.contains(Modes::OLD),
            Some(SpecState::Expiry) => is_result || !modes.contains(Modes::OLD),
        }
    }

    /// Rejects a read of `projection` from the stale input `local` of type
    /// `local_ty` (see `stale_input`) that holds a mutable reference: the
    /// values behind it in the snapshot are those of the input's state, which
    /// differ from those the specification is about, and from those that a
    /// call through a trait binds the input to (see `trait_fn::LaterSnap`).
    /// A read through the dereference of a mutable reference is fine: it
    /// reads the value behind it from the current heap.
    fn check_stale_read(
        &self,
        local: mir::Local,
        local_ty: mir::PlaceTy<'vir>,
        projection: &[mir::PlaceElem<'vir>],
    ) -> EncodeResult<'vir, (), MirPureEnc> {
        let mut place_ty = local_ty;
        for &elem in projection {
            if matches!(elem, mir::ProjectionElem::Deref)
                && matches!(place_ty.ty.kind(), TyKind::Ref(.., ty::Mutability::Mut))
            {
                return Ok(());
            }
            place_ty = place_ty.projection_ty(self.vcx.tcx(), elem);
        }
        if !RustTyDecomposition::from_ty(place_ty.ty, self.context)
            .ty
            .has_deep_snapshot
        {
            return Ok(());
        }
        let read = match self.spec_state {
            Some(SpecState::Expiry) if local.as_usize() == self.body.arg_count => {
                "the result in a pledge"
            }
            Some(SpecState::Expiry) => "an argument in a pledge outside of `old`",
            _ => "an argument in a postcondition outside of `old`",
        };
        Err(EncodeFullError::unsupported(
            format!(
                "use of a value of type `{}`, which holds a mutable reference, read from {read}; \
                 to read the value behind the reference, dereference it (e.g. `*x`), \
                 or read an argument's value before the call inside `old`",
                place_ty.ty
            ),
            vec![self.current_span()],
        ))
    }

    /// Applies `projection` to `base`, an encoded place of type `base_ty`,
    /// for a read in `modes`, which are empty unless the read is rooted at an
    /// argument or the result.
    // TODO: factor this out (duplication with impure encoder)?
    pub(super) fn encode_projection(
        &mut self,
        curr_ver: &Versions<'vir>,
        base_ty: mir::PlaceTy<'vir>,
        base: EncodedPlace<'vir>,
        projection: &[mir::PlaceElem<'vir>],
        modes: Modes,
    ) -> EncodeResult<'vir, EncodedPlace<'vir>, MirPureEnc> {
        let mut place_ty = base_ty;
        let mut encoded_place = base;
        for &elem in projection {
            // The snapshots of the arguments and the result are pinned to a
            // state, so the only read of the heap is the dereference of a
            // mutable reference in an impure context; only that is wrapped.
            let heap_read = self.impure_context
                && matches!(elem, mir::ProjectionElem::Deref)
                && matches!(place_ty.ty.kind(), TyKind::Ref(.., ty::Mutability::Mut));
            encoded_place = self.encode_place_element(curr_ver, place_ty, elem, encoded_place)?;
            place_ty = place_ty.projection_ty(self.vcx.tcx(), elem);
            if heap_read && modes.contains(Modes::OLD) {
                // An `old` around a pinned snapshot would be a no-op, but would
                // break the match with the callee's wand at a call site, where
                // the `old` is labelled. The label is only known at
                // instantiation (`ExprInput::old`).
                let inner = encoded_place.snap;
                encoded_place.snap = self.vcx.mk_lazy_expr(
                    "old_mode_wrap",
                    inner.ty(),
                    Box::new(move |vcx, lctx: ExprInput<'vir>| {
                        use vir::Reify;
                        let reified = inner.reify(vcx, lctx);
                        vcx.mk_old(reified, lctx.old).kind
                    }),
                );
            }
            if heap_read && modes.contains(Modes::BEFORE_EXPIRY) {
                // Silicon evaluates the heap-independent parts of a wand when
                // inhaling it, where `old[lhs]` is undefined, so an `old[lhs]`
                // around a pinned snapshot would be ill-defined there.
                encoded_place.snap = self.vcx.mk_old_lhs_expr(encoded_place.snap);
            }
        }
        // A downcast is always followed by a field of the variant, so no
        // place that is read ends in one.
        assert!(place_ty.variant_index.is_none());

        // In pure code, the snapshot read in `old` holds the values behind its
        // mutable references before the call, but outside of `old` a
        // dereference has to read them after the call, as the heap read of an
        // impure context does (e.g. `*old(x)` is the value at the old address
        // after the call).
        if !self.impure_context
            && modes.contains(Modes::OLD)
            && RustTyDecomposition::from_ty(place_ty.ty, self.context)
                .ty
                .has_deep_snapshot
        {
            return Err(EncodeFullError::unsupported(
                format!(
                    "`old` of a value of type `{}`, which holds a mutable reference, in a \
                     specification of a trait method or of a pure function; to read the \
                     value behind the reference, dereference it inside `old` (e.g. \
                     `old(*x)`) for its value before the call, or outside of it (`*x`) for \
                     its value after",
                    place_ty.ty
                ),
                vec![self.current_span()],
            ));
        }

        if modes.contains(Modes::REL0) {
            encoded_place.snap = self.vcx.mk_rel_expr(encoded_place.snap, 0);
        }
        if modes.contains(Modes::REL1) {
            encoded_place.snap = self.vcx.mk_rel_expr(encoded_place.snap, 1);
        }
        Ok(encoded_place)
    }

    /// The snapshot of `place.local` after `value` is written to `place`: the
    /// old snapshot with only the part at `place` replaced.
    pub(super) fn encode_place_update(
        &mut self,
        curr_ver: &Versions<'vir>,
        place: mir::Place<'vir>,
        mut value: ExprRet<'vir>,
        span: Span,
    ) -> EncodeResult<'vir, ExprRet<'vir>, MirPureEnc> {
        let Some((_, prefix)) = place.projection.split_last() else {
            return Ok(value);
        };
        // The type and snapshot of each place that `place` projects from.
        let mut base_ty = mir::PlaceTy::from_ty(self.body.local_decls[place.local].ty);
        let mut base =
            self.encode_place_with_ref(curr_ver, mir::Place::from(place.local).into())?;
        let mut bases = vec![(base_ty, base.snap)];
        for &elem in prefix {
            base = self.encode_place_element(curr_ver, base_ty, elem, base)?;
            base_ty = base_ty.projection_ty(self.vcx.tcx(), elem);
            bases.push((base_ty, base.snap));
        }
        for ((base_ty, base_snap), &elem) in bases.into_iter().zip(&place.projection[..]).rev() {
            let e_ty = self.ty_use(base_ty.ty)?;
            value = match elem {
                mir::ProjectionElem::Downcast(..) => value,
                mir::ProjectionElem::Field(..) if e_ty.specifics.is_opaque() => {
                    return Err(unsupported_opaque(base_ty.ty, span));
                }
                mir::ProjectionElem::Field(field_idx, _) => e_ty
                    .expect_variant_opt(base_ty.variant_index)
                    .with_field(base_snap.downcast_ty(), field_idx, value)
                    .upcast_ty(),
                mir::ProjectionElem::Deref if base_ty.ty.is_box() => e_ty
                    .expect_structlike()
                    .with_box_value(base_snap.downcast_ty(), value)
                    .upcast_ty(),
                // TODO: array elements need a function on the array snapshot
                // that replaces one element; writes through a `&mut` need its
                // referent's value, which pure code does not have.
                _ => {
                    return Err(EncodeFullError::unsupported(
                        format!(
                            "assignment to a part of a `{}` in pure code: only fields and \
                             boxed values can be assigned to",
                            base_ty.ty
                        ),
                        vec![span],
                    ));
                }
            };
        }
        Ok(value)
    }
}
