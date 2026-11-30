// Keep these traits as the shared adapter contract for generated syntax
// wrappers. The default methods centralize optional-value handling across
// wrapper types. See https://github.com/kazuk/sql-fun/issues/1338.

/// Adapts a syntax wrapper that may contain a value of type `T`.
///
/// Implementations expose the wrapped value through [`Self::as_inner`].
/// The provided methods operate on the resulting [`Option`].
pub trait Opt<T> {
    /// Returns the contained value as `Some`, or `None` if the wrapper is absent.
    fn as_inner(&self) -> Option<T>;

    /// Returns the contained value.
    ///
    /// # Panics
    ///
    /// Panics if the wrapper is absent.
    #[inline]
    fn unwrap(&self) -> T {
        self.as_inner().unwrap()
    }

    /// Returns the contained value as `Ok`.
    ///
    /// # Errors
    ///
    /// If the wrapper is absent, calls `err` to construct the error.
    #[inline]
    fn ok_or_else<E, F>(&self, err: F) -> Result<T, E>
    where
        F: FnOnce() -> E,
    {
        self.as_inner().ok_or_else(err)
    }

    /// Applies `f` to the contained value and returns the result as `Some`.
    ///
    /// If the wrapper is absent, returns `None` without calling `f`.
    #[inline]
    fn map<U, F>(&self, f: F) -> Option<U>
    where
        F: FnOnce(T) -> U,
    {
        self.as_inner().map(f)
    }
}

/// Adapts a syntax wrapper that may contain a list of values of type `T`.
///
/// An absent list is represented by `None`. A present list may be empty.
/// The mapping methods preserve this distinction and collect successful
/// conversions in their original order.
pub trait ListOpt<T: Clone> {
    /// Optional wrapper for an individual list element.
    ///
    /// Conversion from `Some` wraps the element, and conversion from `None`
    /// creates an absent wrapper.
    type OptType: From<Option<T>>;

    /// Returns the contained list as `Some`, including when it is empty.
    /// Returns `None` for an absent list.
    fn as_inner(&self) -> Option<Vec<T>>;

    /// Returns the element wrapper at the zero-based `index`.
    ///
    /// Returns an absent wrapper if the list is absent or the index is
    /// out of range.
    fn get(&self, index: usize) -> Self::OptType {
        let Some(inner) = self.as_inner() else {
            return Self::OptType::from(None);
        };

        Self::OptType::from(inner.get(index).cloned())
    }

    /// Applies `f` to each element and collects the values from present wrappers.
    ///
    /// Absent wrappers produced by `f` are skipped. An absent list returns
    /// `None` without calling `f`. A present list returns `Some`, even
    /// if no values are collected.
    fn map<U, F, V>(&self, f: F) -> Option<Vec<U>>
    where
        F: Fn(T) -> V,
        V: Opt<U>,
    {
        let inner = self.as_inner()?;
        Some(
            inner
                .iter()
                .cloned()
                .filter_map(|v| f(v).as_inner())
                .collect(),
        )
    }

    /// Applies `f` to each element and collects the values returned as `Some`.
    ///
    /// Results of `None` from `f` are skipped. An absent list returns
    /// `None` without calling `f`. A present list returns `Some`, even
    /// if no values are collected.
    fn map_values<U, F>(&self, f: F) -> Option<Vec<U>>
    where
        F: Fn(T) -> Option<U>,
    {
        let inner = self.as_inner()?;
        Some(inner.iter().cloned().filter_map(f).collect())
    }
}
