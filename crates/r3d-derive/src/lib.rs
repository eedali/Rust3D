//! `#[derive(Reflect)]` for property structs and `#[derive(ReflectEnum)]` for plain enums.
//!
//! Field attributes: `#[prop(label = "..", desc = "..", min = 0.0, max = 1.0, step = 0.1, unit = "length", color, skip, readonly)]`.
use proc_macro::TokenStream;
use proc_macro2::TokenStream as Ts;
use quote::quote;
use syn::{Data, DeriveInput, Expr, Fields, Lit, parse_macro_input};

#[derive(Default)]
struct Attrs {
	label: Option<String>,
	desc: Option<String>,
	unit: Option<String>,
	min: Option<Expr>,
	max: Option<Expr>,
	step: Option<Expr>,
	color: bool,
	skip: bool,
	readonly: bool,
}

fn attrs(list: &[syn::Attribute]) -> syn::Result<Attrs> {
	let mut a = Attrs::default();
	let mut doc = String::new();
	for at in list {
		if at.path().is_ident("doc") {
			if let syn::Meta::NameValue(nv) = &at.meta
				&& let Expr::Lit(l) = &nv.value
				&& let Lit::Str(s) = &l.lit
			{
				if !doc.is_empty() {
					doc.push(' ');
				}
				doc.push_str(s.value().trim());
			}
			continue;
		}
		if !at.path().is_ident("prop") {
			continue;
		}
		at.parse_nested_meta(|m| {
			let id = m.path.get_ident().map(|i| i.to_string()).unwrap_or_default();
			match id.as_str() {
				"color" => a.color = true,
				"skip" => a.skip = true,
				"readonly" => a.readonly = true,
				"label" => a.label = Some(m.value()?.parse::<syn::LitStr>()?.value()),
				"desc" => a.desc = Some(m.value()?.parse::<syn::LitStr>()?.value()),
				"unit" => a.unit = Some(m.value()?.parse::<syn::LitStr>()?.value()),
				"min" => a.min = Some(m.value()?.parse()?),
				"max" => a.max = Some(m.value()?.parse()?),
				"step" => a.step = Some(m.value()?.parse()?),
				_ => return Err(m.error("unknown prop attribute")),
			}
			Ok(())
		})?;
	}
	if a.desc.is_none() && !doc.is_empty() {
		a.desc = Some(doc);
	}
	Ok(a)
}

fn title(name: &str) -> String {
	let word = |w: &str| match w {
		"uv" | "fps" | "lut" | "ao" | "ik" | "fk" | "id" | "png" | "jpeg" | "exr" => w.to_uppercase(),
		"webp" => "WebP".into(),
		_ => w[..1].to_uppercase() + &w[1..],
	};
	name.trim_start_matches("r#").split('_').filter(|w| !w.is_empty()).map(word).collect::<Vec<_>>().join(" ")
}

fn opt(e: &Option<Expr>) -> Ts {
	match e {
		Some(e) => quote!(Some((#e) as f64)),
		None => quote!(None),
	}
}

#[proc_macro_derive(Reflect, attributes(prop))]
pub fn derive_reflect(input: TokenStream) -> TokenStream {
	let input = parse_macro_input!(input as DeriveInput);
	let name = &input.ident;
	let (ig, tg, wc) = input.generics.split_for_impl();
	let Data::Struct(s) = &input.data else {
		return syn::Error::new_spanned(name, "Reflect works on structs; use ReflectEnum for plain enums").to_compile_error().into();
	};
	let Fields::Named(fields) = &s.fields else {
		return syn::Error::new_spanned(name, "Reflect needs named fields").to_compile_error().into();
	};
	let (mut get, mut get_mut, mut infos) = (Vec::new(), Vec::new(), Vec::new());
	for f in &fields.named {
		let id = f.ident.as_ref().unwrap();
		let a = match attrs(&f.attrs) {
			Ok(a) => a,
			Err(e) => return e.to_compile_error().into(),
		};
		if a.skip {
			continue;
		}
		let key = id.to_string().trim_start_matches("r#").to_string();
		let label = a.label.clone().unwrap_or_else(|| title(&key));
		let desc = a.desc.clone().unwrap_or_default();
		let unit = a.unit.clone().unwrap_or_default();
		let (min, max, step, color, readonly) = (opt(&a.min), opt(&a.max), opt(&a.step), a.color, a.readonly);
		get.push(quote!(#key => Some(&self.#id as &dyn ::r3d_core::reflect::Reflect),));
		get_mut.push(quote!(#key => Some(&mut self.#id as &mut dyn ::r3d_core::reflect::Reflect),));
		infos.push(quote!(::r3d_core::reflect::PropInfo {
			name: #key.into(), label: #label.into(), desc: #desc.into(), unit: #unit.into(),
			kind: ::r3d_core::reflect::Reflect::kind(&self.#id), min: #min, max: #max, step: #step, color: #color, readonly: #readonly,
		}));
	}
	quote! {
		impl #ig ::r3d_core::reflect::Reflect for #name #tg #wc {
			fn kind(&self) -> ::r3d_core::reflect::PropKind { ::r3d_core::reflect::PropKind::Struct }
			fn value(&self) -> ::r3d_core::Value { ::r3d_core::reflect::struct_value(self) }
			fn assign(&mut self, v: &::r3d_core::Value) -> Result<(), ::r3d_core::PropError> { ::r3d_core::reflect::assign_struct(self, v) }
			fn child(&self, key: &str) -> Option<&dyn ::r3d_core::reflect::Reflect> { match key { #(#get)* _ => None } }
			fn child_mut(&mut self, key: &str) -> Option<&mut dyn ::r3d_core::reflect::Reflect> { match key { #(#get_mut)* _ => None } }
			fn fields(&self) -> Vec<::r3d_core::reflect::PropInfo> { vec![#(#infos),*] }
		}
	}
	.into()
}

/// Plain enums: values are their snake_case names. Also gives `ALL`, `as_str`, `from_str`.
#[proc_macro_derive(ReflectEnum, attributes(prop))]
pub fn derive_enum(input: TokenStream) -> TokenStream {
	let input = parse_macro_input!(input as DeriveInput);
	let name = &input.ident;
	let Data::Enum(e) = &input.data else {
		return syn::Error::new_spanned(name, "ReflectEnum works on enums").to_compile_error().into();
	};
	let (mut ids, mut keys, mut labels) = (Vec::new(), Vec::new(), Vec::new());
	for v in &e.variants {
		if !matches!(v.fields, Fields::Unit) {
			return syn::Error::new_spanned(v, "ReflectEnum variants carry no data").to_compile_error().into();
		}
		let a = match attrs(&v.attrs) {
			Ok(a) => a,
			Err(e) => return e.to_compile_error().into(),
		};
		let raw = v.ident.to_string();
		let mut key = String::new();
		for (i, c) in raw.chars().enumerate() {
			if c.is_uppercase() && i > 0 && !raw.as_bytes()[i - 1].is_ascii_uppercase() && !raw.as_bytes()[i - 1].is_ascii_digit() {
				key.push('_');
			}
			key.extend(c.to_lowercase());
		}
		labels.push(a.label.unwrap_or_else(|| title(&key)));
		keys.push(key);
		ids.push(&v.ident);
	}
	quote! {
		impl #name {
			pub const ALL: &'static [#name] = &[#(#name::#ids),*];
			pub const NAMES: &'static [(&'static str, &'static str)] = &[#((#keys, #labels)),*];
			pub fn as_str(&self) -> &'static str { match self { #(#name::#ids => #keys),* } }
			pub fn from_name(s: &str) -> Option<Self> { match s { #(#keys => Some(#name::#ids),)* _ => None } }
		}
		impl ::r3d_core::reflect::Reflect for #name {
			fn kind(&self) -> ::r3d_core::reflect::PropKind {
				::r3d_core::reflect::PropKind::Enum(Self::NAMES.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect())
			}
			fn value(&self) -> ::r3d_core::Value { ::r3d_core::Value::Str(self.as_str().into()) }
			fn assign(&mut self, v: &::r3d_core::Value) -> Result<(), ::r3d_core::PropError> {
				let s = match v {
					::r3d_core::Value::Str(s) => Self::from_name(s),
					::r3d_core::Value::Int(i) => Self::ALL.get(*i as usize).copied(),
					::r3d_core::Value::Float(f) => Self::ALL.get(*f as usize).copied(),
					_ => None,
				};
				match s {
					Some(x) => { *self = x; Ok(()) }
					None => Err(::r3d_core::PropError::BadValue(format!("expected one of {}", Self::NAMES.iter().map(|x| x.0).collect::<Vec<_>>().join(", ")))),
				}
			}
		}
		impl ::serde::Serialize for #name {
			fn serialize<S: ::serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { s.serialize_str(self.as_str()) }
		}
		impl<'de> ::serde::Deserialize<'de> for #name {
			fn deserialize<D: ::serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
				let s = <::std::string::String as ::serde::Deserialize>::deserialize(d)?;
				let tidy = s.trim().to_lowercase().replace([' ', '-'], "_");
				Self::from_name(&s).or_else(|| Self::from_name(&tidy)).ok_or_else(|| ::serde::de::Error::custom(format!("'{}' is not one of {}", s, Self::NAMES.iter().map(|x| x.0).collect::<Vec<_>>().join(", "))))
			}
		}
		impl ::schemars::JsonSchema for #name {
			fn schema_name() -> ::std::borrow::Cow<'static, str> { stringify!(#name).into() }
			fn json_schema(_: &mut ::schemars::SchemaGenerator) -> ::schemars::Schema {
				::schemars::json_schema!({ "type": "string", "enum": [#(#keys),*] })
			}
		}
	}
	.into()
}
