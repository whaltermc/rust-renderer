//! Minimal SPIR-V module model and the transforms WebGPU needs.

use std::collections::{HashMap, HashSet};

pub mod op {
    pub const NAME: u16 = 5;
    pub const MEMBER_NAME: u16 = 6;
    pub const ENTRY_POINT: u16 = 15;
    pub const CAPABILITY: u16 = 17;
    pub const TYPE_VOID: u16 = 19;
    pub const TYPE_BOOL: u16 = 20;
    pub const TYPE_INT: u16 = 21;
    pub const TYPE_FLOAT: u16 = 22;
    pub const TYPE_VECTOR: u16 = 23;
    pub const TYPE_MATRIX: u16 = 24;
    pub const TYPE_IMAGE: u16 = 25;
    pub const TYPE_SAMPLER: u16 = 26;
    pub const TYPE_SAMPLED_IMAGE: u16 = 27;
    pub const TYPE_ARRAY: u16 = 28;
    pub const TYPE_RUNTIME_ARRAY: u16 = 29;
    pub const TYPE_STRUCT: u16 = 30;
    pub const TYPE_POINTER: u16 = 32;
    pub const TYPE_FUNCTION: u16 = 33;
    pub const TYPE_FORWARD_POINTER: u16 = 39;
    pub const CONSTANT: u16 = 43;
    pub const CONSTANT_COMPOSITE: u16 = 44;
    pub const FUNCTION: u16 = 54;
    pub const FUNCTION_PARAMETER: u16 = 55;
    pub const FUNCTION_CALL: u16 = 57;
    pub const VARIABLE: u16 = 59;
    pub const LOAD: u16 = 61;
    pub const ACCESS_CHAIN: u16 = 65;
    pub const IN_BOUNDS_ACCESS_CHAIN: u16 = 66;
    pub const DECORATE: u16 = 71;
    pub const MEMBER_DECORATE: u16 = 72;
    pub const COMPOSITE_CONSTRUCT: u16 = 80;
    pub const COMPOSITE_EXTRACT: u16 = 81;
    pub const COPY_OBJECT: u16 = 83;
    pub const SAMPLED_IMAGE: u16 = 86;
    pub const IMAGE_FETCH: u16 = 95;
    pub const IMAGE: u16 = 100;
    pub const IMAGE_QUERY_SIZE_LOD: u16 = 103;
    pub const IMAGE_QUERY_SIZE: u16 = 104;
    pub const IMUL: u16 = 132;
    pub const SHIFT_RIGHT_ARITHMETIC: u16 = 195;
    pub const BITWISE_AND: u16 = 199;
    pub const STORE: u16 = 62;
    pub const FUNCTION_END: u16 = 56;
    pub const LABEL: u16 = 248;
    pub const RETURN: u16 = 253;
}

pub mod dec {
    pub const BLOCK: u32 = 2;
    pub const BUFFER_BLOCK: u32 = 3;
    pub const ROW_MAJOR: u32 = 4;
    pub const ARRAY_STRIDE: u32 = 6;
    pub const MATRIX_STRIDE: u32 = 7;
    pub const BUILTIN: u32 = 11;
    pub const NO_PERSPECTIVE: u32 = 13;
    pub const FLAT: u32 = 14;
    pub const PATCH: u32 = 15;
    pub const CENTROID: u32 = 16;
    pub const SAMPLE: u32 = 17;
    pub const INVARIANT: u32 = 18;
    pub const LOCATION: u32 = 30;
    pub const COMPONENT: u32 = 31;
    pub const INDEX: u32 = 32;
    pub const BINDING: u32 = 33;
    pub const DESCRIPTOR_SET: u32 = 34;
    pub const OFFSET: u32 = 35;
}

pub const SC_UNIFORM_CONSTANT: u32 = 0;
pub const SC_INPUT: u32 = 1;
pub const SC_UNIFORM: u32 = 2;
pub const SC_OUTPUT: u32 = 3;
pub const SC_PRIVATE: u32 = 6;
pub const SC_STORAGE_BUFFER: u32 = 12;

#[derive(Clone, Debug)]
pub struct Inst {
    pub op: u16,
    pub args: Vec<u32>,
}

impl Inst {
    pub fn new(op: u16, args: Vec<u32>) -> Self {
        Self { op, args }
    }
}

pub fn literal_string(words: &[u32]) -> String {
    let mut bytes = Vec::new();
    for w in words {
        for b in w.to_le_bytes() {
            if b == 0 {
                return String::from_utf8_lossy(&bytes).into_owned();
            }
            bytes.push(b);
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn string_words(s: &str) -> Vec<u32> {
    let mut bytes = s.as_bytes().to_vec();
    bytes.push(0);
    while bytes.len() % 4 != 0 {
        bytes.push(0);
    }
    bytes
        .chunks(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

pub struct Module {
    pub header: [u32; 5],
    pub insts: Vec<Inst>,
}

impl Module {
    pub fn parse(words: &[u32]) -> Result<Self, String> {
        if words.len() < 5 || words[0] != 0x0723_0203 {
            return Err("invalid SPIR-V header".into());
        }
        let mut insts = Vec::new();
        let mut i = 5;
        while i < words.len() {
            let count = (words[i] >> 16) as usize;
            let opcode = (words[i] & 0xffff) as u16;
            if count == 0 || i + count > words.len() {
                return Err("truncated SPIR-V".into());
            }
            insts.push(Inst::new(opcode, words[i + 1..i + count].to_vec()));
            i += count;
        }
        Ok(Self {
            header: [words[0], words[1], words[2], words[3], words[4]],
            insts,
        })
    }

    pub fn words(&self) -> Vec<u32> {
        let mut out = self.header.to_vec();
        for i in &self.insts {
            out.push((((i.args.len() + 1) as u32) << 16) | u32::from(i.op));
            out.extend_from_slice(&i.args);
        }
        out
    }

    pub fn id(&mut self) -> u32 {
        let id = self.header[3];
        self.header[3] += 1;
        id
    }

    fn first_index(&self, pred: impl Fn(u16) -> bool) -> usize {
        self.insts.iter().position(|i| pred(i.op)).unwrap_or(self.insts.len())
    }

    /// Append a type, constant or global variable at the end of the global section.
    pub fn add_global(&mut self, inst: Inst) {
        let at = self.first_index(|o| o == op::FUNCTION);
        self.insts.insert(at, inst);
    }

    pub fn add_annotation(&mut self, inst: Inst) {
        let at = self.first_index(|o| (19..=39).contains(&o) || o == op::CONSTANT);
        self.insts.insert(at, inst);
    }

    pub fn add_name(&mut self, target: u32, name: &str) {
        let mut args = vec![target];
        args.extend(string_words(name));
        let at = self.first_index(|o| {
            o == op::DECORATE || o == op::MEMBER_DECORATE || (19..=39).contains(&o)
        });
        self.insts.insert(at, Inst::new(op::NAME, args));
    }

    pub fn set_decoration(&mut self, target: u32, decoration: u32, value: u32) {
        for i in &mut self.insts {
            if i.op == op::DECORATE && i.args[0] == target && i.args[1] == decoration {
                i.args[2] = value;
                return;
            }
        }
        self.add_annotation(Inst::new(op::DECORATE, vec![target, decoration, value]));
    }

    pub fn has_capability(&self, cap: u32) -> bool {
        self.insts.iter().any(|i| i.op == op::CAPABILITY && i.args[0] == cap)
    }

    pub fn add_capability(&mut self, cap: u32) {
        if !self.has_capability(cap) {
            self.insts.insert(0, Inst::new(op::CAPABILITY, vec![cap]));
        }
    }

    /// Find an identical type declaration or create it.
    pub fn type_id(&mut self, opcode: u16, args: &[u32]) -> u32 {
        for i in &self.insts {
            if i.op == opcode && i.args.len() == args.len() + 1 && i.args[1..] == *args {
                return i.args[0];
            }
        }
        let id = self.id();
        let mut all = vec![id];
        all.extend_from_slice(args);
        self.add_global(Inst::new(opcode, all));
        id
    }

    pub fn const_u32(&mut self, ty: u32, value: u32) -> u32 {
        for i in &self.insts {
            if i.op == op::CONSTANT && i.args.len() == 3 && i.args[0] == ty && i.args[2] == value {
                return i.args[1];
            }
        }
        let id = self.id();
        self.add_global(Inst::new(op::CONSTANT, vec![ty, id, value]));
        id
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageType {
    pub sampled_type: u32,
    pub dim: u32,
    pub depth: u32,
    pub arrayed: u32,
    pub ms: u32,
    pub sampled: u32,
}

#[derive(Clone, Debug)]
pub enum Type {
    Void,
    Bool,
    Int { width: u32, signed: bool },
    Float { width: u32 },
    Vector { elem: u32, count: u32 },
    Matrix { column: u32, count: u32 },
    Image(ImageType),
    Sampler,
    SampledImage { image: u32 },
    Array { elem: u32, len: u32 },
    RuntimeArray { elem: u32 },
    Struct { members: Vec<u32> },
    Pointer { class: u32, pointee: u32 },
    Other,
}

#[derive(Default)]
pub struct Info {
    pub types: HashMap<u32, Type>,
    /// Low word of scalar constants.
    pub constants: HashMap<u32, u32>,
    pub names: HashMap<u32, String>,
    pub member_names: HashMap<(u32, u32), String>,
    pub decorations: HashMap<u32, Vec<(u32, u32)>>,
    pub member_decorations: HashMap<(u32, u32), Vec<(u32, u32)>>,
    /// Module-scope variables: (id, pointer type, storage class).
    pub variables: Vec<(u32, u32, u32)>,
}

impl Info {
    pub fn collect(m: &Module) -> Self {
        let mut info = Info::default();
        let mut in_function = false;
        for i in &m.insts {
            let a = &i.args;
            let ty = match i.op {
                op::TYPE_VOID => Some(Type::Void),
                op::TYPE_BOOL => Some(Type::Bool),
                op::TYPE_INT => Some(Type::Int { width: a[1], signed: a[2] != 0 }),
                op::TYPE_FLOAT => Some(Type::Float { width: a[1] }),
                op::TYPE_VECTOR => Some(Type::Vector { elem: a[1], count: a[2] }),
                op::TYPE_MATRIX => Some(Type::Matrix { column: a[1], count: a[2] }),
                op::TYPE_IMAGE => Some(Type::Image(ImageType {
                    sampled_type: a[1],
                    dim: a[2],
                    depth: a[3],
                    arrayed: a[4],
                    ms: a[5],
                    sampled: a[6],
                })),
                op::TYPE_SAMPLER => Some(Type::Sampler),
                op::TYPE_SAMPLED_IMAGE => Some(Type::SampledImage { image: a[1] }),
                op::TYPE_ARRAY => Some(Type::Array { elem: a[1], len: a[2] }),
                op::TYPE_RUNTIME_ARRAY => Some(Type::RuntimeArray { elem: a[1] }),
                op::TYPE_STRUCT => Some(Type::Struct { members: a[1..].to_vec() }),
                op::TYPE_POINTER => Some(Type::Pointer { class: a[1], pointee: a[2] }),
                op::TYPE_FUNCTION | op::TYPE_FORWARD_POINTER => Some(Type::Other),
                _ => None,
            };
            if let Some(t) = ty {
                info.types.insert(a[0], t);
                continue;
            }
            match i.op {
                op::NAME => {
                    info.names.insert(a[0], literal_string(&a[1..]));
                }
                op::MEMBER_NAME => {
                    info.member_names.insert((a[0], a[1]), literal_string(&a[2..]));
                }
                op::DECORATE => info
                    .decorations
                    .entry(a[0])
                    .or_default()
                    .push((a[1], a.get(2).copied().unwrap_or(0))),
                op::MEMBER_DECORATE => info
                    .member_decorations
                    .entry((a[0], a[1]))
                    .or_default()
                    .push((a[2], a.get(3).copied().unwrap_or(0))),
                op::CONSTANT => {
                    info.constants.insert(a[1], a[2]);
                }
                op::FUNCTION => in_function = true,
                op::VARIABLE if !in_function => info.variables.push((a[1], a[0], a[2])),
                _ => {}
            }
        }
        info
    }

    pub fn decoration(&self, id: u32, d: u32) -> Option<u32> {
        self.decorations
            .get(&id)?
            .iter()
            .find(|(k, _)| *k == d)
            .map(|(_, v)| *v)
    }

    pub fn member_decoration(&self, id: u32, member: u32, d: u32) -> Option<u32> {
        self.member_decorations
            .get(&(id, member))?
            .iter()
            .find(|(k, _)| *k == d)
            .map(|(_, v)| *v)
    }

    pub fn name(&self, id: u32) -> &str {
        self.names.get(&id).map_or("", |s| s.as_str())
    }

    pub fn pointee(&self, ptr: u32) -> u32 {
        match self.types.get(&ptr) {
            Some(Type::Pointer { pointee, .. }) => *pointee,
            _ => 0,
        }
    }

    pub fn array_len(&self, len_id: u32) -> u32 {
        self.constants.get(&len_id).copied().unwrap_or(1)
    }
}

/// A combined image/sampler uniform after splitting.
#[derive(Clone, Debug)]
pub struct SamplerVar {
    pub name: String,
    pub image: ImageType,
    /// GLSL sampled component type: 0 float, 1 int, 2 uint.
    pub component: u32,
    /// Array length (1 for non-arrays).
    pub count: u32,
    pub is_array: bool,
    /// (image variable, sampler variable) per array element: arrays are expanded because
    /// WebGPU has no binding arrays without optional features.
    pub vars: Vec<(u32, u32)>,
}

fn component_of(info: &Info, ty: u32) -> u32 {
    match info.types.get(&ty) {
        Some(Type::Int { signed: true, .. }) => 1,
        Some(Type::Int { signed: false, .. }) => 2,
        _ => 0,
    }
}

/// Replace combined image/sampler variables (and pointer-typed function parameters) with a
/// separate image and sampler, recombining them with `OpSampledImage` at each load. Sampler
/// arrays become one variable per element, so they may only be indexed with constants.
pub fn split_samplers(m: &mut Module) -> Result<Vec<SamplerVar>, String> {
    let info = Info::collect(m);
    // Pointer types (UniformConstant) to sampled images or arrays of them.
    let mut ptr_kind: HashMap<u32, (u32, Option<u32>)> = HashMap::new(); // ptr -> (sampled image, array len id)
    for (id, t) in &info.types {
        if let Type::Pointer { class: SC_UNIFORM_CONSTANT, pointee } = t {
            match info.types.get(pointee) {
                Some(Type::SampledImage { .. }) => {
                    ptr_kind.insert(*id, (*pointee, None));
                }
                Some(Type::Array { elem, len }) => {
                    if matches!(info.types.get(elem), Some(Type::SampledImage { .. })) {
                        ptr_kind.insert(*id, (*elem, Some(*len)));
                    }
                }
                _ => {}
            }
        }
    }
    if ptr_kind.is_empty() {
        return Ok(Vec::new());
    }
    specialize_sampler_parameters(m, &ptr_kind)?;
    let sampler_ty = m.type_id(op::TYPE_SAMPLER, &[]);
    let image_of = |si: u32| match info.types.get(&si) {
        Some(Type::SampledImage { image }) => *image,
        _ => 0,
    };
    let mut kinds: Vec<(u32, (u32, Option<u32>))> = ptr_kind.iter().map(|(a, b)| (*a, *b)).collect();
    kinds.sort();
    let ps = m.type_id(op::TYPE_POINTER, &[SC_UNIFORM_CONSTANT, sampler_ty]);
    let mut element_ptr: HashMap<u32, u32> = HashMap::new(); // sampled image -> image ptr
    for (_, (si, _)) in kinds {
        let img = image_of(si);
        let pi = m.type_id(op::TYPE_POINTER, &[SC_UNIFORM_CONSTANT, img]);
        element_ptr.insert(si, pi);
    }

    let mut pairs: HashMap<u32, (u32, u32)> = HashMap::new();
    let mut arrays: HashMap<u32, Vec<(u32, u32)>> = HashMap::new();
    let mut samplers = Vec::new();
    let mut new_vars = Vec::new();
    for &(var, ptr_ty, class) in &info.variables {
        if class != SC_UNIFORM_CONSTANT {
            continue;
        }
        let Some(&(si, len)) = ptr_kind.get(&ptr_ty) else {
            continue;
        };
        let count = len.map_or(1, |l| info.array_len(l));
        let pi = element_ptr[&si];
        let vars: Vec<(u32, u32)> = (0..count)
            .map(|_| {
                let iv = m.id();
                let sv = m.id();
                new_vars.push(Inst::new(op::VARIABLE, vec![pi, iv, SC_UNIFORM_CONSTANT]));
                new_vars.push(Inst::new(op::VARIABLE, vec![ps, sv, SC_UNIFORM_CONSTANT]));
                (iv, sv)
            })
            .collect();
        if len.is_some() {
            arrays.insert(var, vars.clone());
        } else {
            pairs.insert(var, vars[0]);
        }
        let image = match info.types.get(&image_of(si)) {
            Some(Type::Image(it)) => *it,
            _ => ImageType { sampled_type: 0, dim: 1, depth: 0, arrayed: 0, ms: 0, sampled: 1 },
        };
        samplers.push(SamplerVar {
            name: info.name(var).to_string(),
            image,
            component: component_of(&info, image.sampled_type),
            count,
            is_array: len.is_some(),
            vars,
        });
    }

    // Rewrite function bodies.
    let start = m.insts.iter().position(|i| i.op == op::FUNCTION).unwrap_or(m.insts.len());
    let body = m.insts.split_off(start);
    let mut out: Vec<Inst> = Vec::with_capacity(body.len() + 64);
    for inst in body {
        let a = &inst.args;
        match inst.op {
            op::ACCESS_CHAIN | op::IN_BOUNDS_ACCESS_CHAIN if arrays.contains_key(&a[2]) => {
                let Some(&index) = info.constants.get(&a[3]) else {
                    return Err("sampler arrays can only be indexed with constant expressions".into());
                };
                let element = arrays[&a[2]].get(index as usize).copied();
                let element = element.ok_or("sampler array index out of bounds")?;
                pairs.insert(a[1], element);
            }
            op::COPY_OBJECT if pairs.contains_key(&a[2]) => {
                let p = pairs[&a[2]];
                pairs.insert(a[1], p);
            }
            op::LOAD if arrays.contains_key(&a[2]) => {
                return Err("passing whole sampler arrays is not supported".into());
            }
            op::LOAD if pairs.contains_key(&a[2]) => {
                let (pi, ps) = pairs[&a[2]];
                let si = a[0];
                let img = image_of(si);
                let li = m.id();
                let ls = m.id();
                out.push(Inst::new(op::LOAD, vec![img, li, pi]));
                out.push(Inst::new(op::LOAD, vec![sampler_ty, ls, ps]));
                out.push(Inst::new(op::SAMPLED_IMAGE, vec![si, a[1], li, ls]));
            }
            _ => out.push(inst),
        }
    }
    m.insts.extend(out);

    // Swap the old variables for the new ones.
    let old: HashSet<u32> = info
        .variables
        .iter()
        .filter(|(v, _, _)| pairs.contains_key(v) || arrays.contains_key(v))
        .map(|(v, _, _)| *v)
        .collect();
    m.insts.retain(|i| match i.op {
        op::VARIABLE => !old.contains(&i.args[1]),
        op::NAME | op::DECORATE => !old.contains(&i.args[0]),
        _ => true,
    });
    for v in new_vars {
        m.add_global(v);
    }
    for s in &samplers {
        for (k, &(image_var, sampler_var)) in s.vars.iter().enumerate() {
            let element = if s.is_array { format!("{}_{k}", s.name) } else { s.name.clone() };
            m.add_name(image_var, &element);
            m.add_name(sampler_var, &format!("{element}_sampler"));
        }
    }
    Ok(samplers)
}

/// WebGPU has no texel buffers: turn `samplerBuffer` images into 2D textures of width 4096
/// and rewrite texel fetches to 2D coordinates.
pub fn lower_texel_buffers(m: &mut Module) {
    let mut buffer_images = HashSet::new();
    for i in &mut m.insts {
        if i.op == op::TYPE_IMAGE && i.args[2] == 5 && i.args[6] == 1 {
            i.args[2] = 1;
            buffer_images.insert(i.args[0]);
        }
    }
    if buffer_images.is_empty() {
        return;
    }
    const SAMPLED_BUFFER: u32 = 46;
    m.insts
        .retain(|i| !(i.op == op::CAPABILITY && i.args[0] == SAMPLED_BUFFER));
    let int = m.type_id(op::TYPE_INT, &[32, 1]);
    let ivec2 = m.type_id(op::TYPE_VECTOR, &[int, 2]);
    let c0 = m.const_u32(int, 0);
    let mask = m.const_u32(int, 4095);
    let shift = m.const_u32(int, 12);

    let mut value_types: HashMap<u32, u32> = HashMap::new();
    for i in &m.insts {
        if matches!(i.op, op::LOAD | op::IMAGE | op::COPY_OBJECT | op::FUNCTION_PARAMETER) && i.args.len() >= 2 {
            value_types.insert(i.args[1], i.args[0]);
        }
    }
    let is_buffer = |v: &u32| value_types.get(v).is_some_and(|t| buffer_images.contains(t));
    let insts = std::mem::take(&mut m.insts);
    let mut out = Vec::with_capacity(insts.len() + 16);
    let mut queries = false;
    for inst in insts {
        match inst.op {
            op::IMAGE_FETCH if is_buffer(&inst.args[2]) => {
                let a = inst.args;
                let and = m.header[3];
                let shr = and + 1;
                let vec = and + 2;
                m.header[3] += 3;
                out.push(Inst::new(op::BITWISE_AND, vec![int, and, a[3], mask]));
                out.push(Inst::new(op::SHIFT_RIGHT_ARITHMETIC, vec![int, shr, a[3], shift]));
                out.push(Inst::new(op::COMPOSITE_CONSTRUCT, vec![ivec2, vec, and, shr]));
                out.push(Inst::new(op::IMAGE_FETCH, vec![a[0], a[1], a[2], vec, 0x2, c0]));
            }
            op::IMAGE_QUERY_SIZE if is_buffer(&inst.args[2]) => {
                let a = inst.args;
                let size = m.header[3];
                let x = size + 1;
                let y = size + 2;
                m.header[3] += 3;
                out.push(Inst::new(op::IMAGE_QUERY_SIZE_LOD, vec![ivec2, size, a[2], c0]));
                out.push(Inst::new(op::COMPOSITE_EXTRACT, vec![int, x, size, 0]));
                out.push(Inst::new(op::COMPOSITE_EXTRACT, vec![int, y, size, 1]));
                out.push(Inst::new(op::IMUL, vec![a[0], a[1], x, y]));
                queries = true;
            }
            _ => out.push(inst),
        }
    }
    m.insts = out;
    if queries {
        m.add_capability(50); // ImageQuery
    }
}

// ---------------------------------------------------------------------------------------------
// Shader interfaces. naga (and so the GLES path) accepts only scalar and vector inputs and
// outputs, and WebGPU requires every fragment input to be written by the vertex stage with the
// same interpolation.

const INTERPOLATION: [u32; 4] = [dec::NO_PERSPECTIVE, dec::FLAT, dec::CENTROID, dec::SAMPLE];

impl Module {
    /// Adds a decoration without operands.
    fn add_flag(&mut self, target: u32, decoration: u32) {
        let present = self
            .insts
            .iter()
            .any(|i| i.op == op::DECORATE && i.args[0] == target && i.args[1] == decoration);
        if !present {
            self.add_annotation(Inst::new(op::DECORATE, vec![target, decoration]));
        }
    }

    fn remove_decorations(&mut self, target: u32, decorations: &[u32]) {
        self.insts
            .retain(|i| !(i.op == op::DECORATE && i.args[0] == target && decorations.contains(&i.args[1])));
    }

    /// Index of the entry point instruction and of its first interface id.
    fn entry_point(&self) -> Option<(usize, usize)> {
        let at = self.insts.iter().position(|i| i.op == op::ENTRY_POINT)?;
        let args = &self.insts[at].args;
        // The name is a nul-terminated string starting at operand 2.
        let end = (2..args.len()).find(|&k| args[k].to_le_bytes().contains(&0))?;
        Some((at, end + 1))
    }

    fn replace_interface(&mut self, var: u32, with: &[u32]) {
        let Some((at, start)) = self.entry_point() else {
            return;
        };
        let args = &mut self.insts[at].args;
        if let Some(k) = (start..args.len()).find(|&k| args[k] == var) {
            args.splice(k..=k, with.iter().copied());
        }
    }
}

/// Turns input and output variables into private globals, fixing up the pointer types of
/// every access chain into them.
fn move_to_private(m: &mut Module, info: &Info, vars: &[(u32, u32)]) {
    let mut moved: HashSet<u32> = vars.iter().map(|&(var, _)| var).collect();
    let mut chains: Vec<(u32, u32)> = Vec::new();
    for inst in &m.insts {
        let chain = matches!(inst.op, op::ACCESS_CHAIN | op::IN_BOUNDS_ACCESS_CHAIN | op::COPY_OBJECT);
        if chain && moved.contains(&inst.args[2]) {
            moved.insert(inst.args[1]);
            chains.push((inst.args[1], inst.args[0]));
        }
    }
    let mut retyped = HashMap::new();
    for (result, old_type) in chains {
        let pointee = info.pointee(old_type);
        let new_type = m.type_id(op::TYPE_POINTER, &[SC_PRIVATE, pointee]);
        retyped.insert(result, new_type);
    }
    for inst in &mut m.insts {
        if matches!(inst.op, op::ACCESS_CHAIN | op::IN_BOUNDS_ACCESS_CHAIN | op::COPY_OBJECT) {
            if let Some(&t) = retyped.get(&inst.args[1]) {
                inst.args[0] = t;
            }
        }
    }
    for &(var, pointee) in vars {
        let pointer = m.type_id(op::TYPE_POINTER, &[SC_PRIVATE, pointee]);
        m.insts.retain(|i| !(i.op == op::VARIABLE && i.args[1] == var));
        m.add_global(Inst::new(op::VARIABLE, vec![pointer, var, SC_PRIVATE]));
        let mut remove = vec![dec::LOCATION, dec::COMPONENT, dec::INDEX, dec::INVARIANT];
        remove.extend_from_slice(&INTERPOLATION);
        m.remove_decorations(var, &remove);
        m.replace_interface(var, &[]);
    }
}

/// Drops a variable from the stage interface; it keeps working as an ordinary global.
pub fn privatize(m: &mut Module, var: u32) {
    let info = Info::collect(m);
    let Some(&(_, pointer, _)) = info.variables.iter().find(|v| v.0 == var) else {
        return;
    };
    let pointee = info.pointee(pointer);
    move_to_private(m, &info, &[(var, pointee)]);
}

struct LeafPath {
    path: Vec<u32>,
    ty: u32,
    location: u32,
    flags: Vec<u32>,
}

fn leaves(info: &Info, ty: u32, path: &mut Vec<u32>, location: &mut u32, flags: &[u32], out: &mut Vec<LeafPath>) {
    match info.types.get(&ty) {
        Some(Type::Array { elem, len }) => {
            for i in 0..info.array_len(*len) {
                path.push(i);
                leaves(info, *elem, path, location, flags, out);
                path.pop();
            }
        }
        Some(Type::Matrix { column, count }) => {
            for i in 0..*count {
                path.push(i);
                leaves(info, *column, path, location, flags, out);
                path.pop();
            }
        }
        Some(Type::Struct { members }) => {
            for (j, member) in members.iter().enumerate() {
                let j = j as u32;
                let mut inner = flags.to_vec();
                inner.extend(
                    INTERPOLATION
                        .iter()
                        .filter(|&&d| info.member_decoration(ty, j, d).is_some() && !flags.contains(&d)),
                );
                path.push(j);
                leaves(info, *member, path, location, &inner, out);
                path.pop();
            }
        }
        _ => {
            out.push(LeafPath {
                path: path.clone(),
                ty,
                location: *location,
                flags: flags.to_vec(),
            });
            let wide = matches!(info.types.get(&ty), Some(Type::Vector { elem, count })
                if *count > 2 && matches!(info.types.get(elem), Some(Type::Float { width: 64 })));
            *location += if wide { 2 } else { 1 };
        }
    }
}

/// Splits array, matrix and struct inputs and outputs into one variable per vector. The
/// shader keeps using a private copy that is filled at the start of the entry point and
/// written back before it returns.
pub fn flatten_interface(m: &mut Module) {
    let info = Info::collect(m);
    let Some(function) = m.insts.iter().find(|i| i.op == op::ENTRY_POINT).map(|i| i.args[1]) else {
        return;
    };
    let composite: Vec<(u32, u32, u32)> = info
        .variables
        .iter()
        .filter(|&&(var, pointer, class)| {
            let mut ty = info.pointee(pointer);
            let builtin = info.decoration(var, dec::BUILTIN).is_some() || {
                if let Some(Type::Array { elem, .. }) = info.types.get(&ty) {
                    ty = *elem;
                }
                info.member_decoration(ty, 0, dec::BUILTIN).is_some()
            };
            (class == SC_INPUT || class == SC_OUTPUT)
                && !builtin
                && matches!(
                    info.types.get(&info.pointee(pointer)),
                    Some(Type::Array { .. } | Type::Matrix { .. } | Type::Struct { .. })
                )
        })
        .map(|&(var, pointer, class)| (var, info.pointee(pointer), class))
        .collect();
    if composite.is_empty() {
        return;
    }
    let int = m.type_id(op::TYPE_INT, &[32, 1]);
    // (class, private variable, leaf variable, leaf type, pointer to private leaf, indices)
    let mut copies: Vec<(u32, u32, u32, u32, u32, Vec<u32>)> = Vec::new();
    let mut splits = Vec::new();
    for &(var, pointee, class) in &composite {
        let mut location = info.decoration(var, dec::LOCATION).unwrap_or(0);
        let index = info.decoration(var, dec::INDEX);
        let flags: Vec<u32> = INTERPOLATION
            .iter()
            .copied()
            .filter(|&d| info.decoration(var, d).is_some())
            .collect();
        let mut list = Vec::new();
        leaves(&info, pointee, &mut Vec::new(), &mut location, &flags, &mut list);
        let name = info.name(var).to_string();
        let mut ids = Vec::new();
        for (k, leaf) in list.into_iter().enumerate() {
            let pointer = m.type_id(op::TYPE_POINTER, &[class, leaf.ty]);
            let id = m.id();
            m.add_global(Inst::new(op::VARIABLE, vec![pointer, id, class]));
            m.set_decoration(id, dec::LOCATION, leaf.location);
            if let Some(index) = index {
                m.set_decoration(id, dec::INDEX, index);
            }
            for flag in &leaf.flags {
                m.add_flag(id, *flag);
            }
            m.add_name(id, &format!("{name}_{k}"));
            let private_pointer = m.type_id(op::TYPE_POINTER, &[SC_PRIVATE, leaf.ty]);
            let indices: Vec<u32> = leaf.path.iter().map(|&i| m.const_u32(int, i)).collect();
            copies.push((class, var, id, leaf.ty, private_pointer, indices));
            ids.push(id);
        }
        splits.push((var, pointee, ids));
    }
    for (var, _, ids) in &splits {
        m.replace_interface(*var, ids);
    }
    let vars: Vec<(u32, u32)> = splits.iter().map(|&(var, pointee, _)| (var, pointee)).collect();
    move_to_private(m, &info, &vars);

    // Copy code for the start of the entry point and before each of its returns.
    let copy = |m: &mut Module, class: u32| -> Vec<Inst> {
        let mut out = Vec::new();
        for (c, var, leaf, ty, pointer, indices) in &copies {
            if *c != class {
                continue;
            }
            let (access, value) = (m.id(), m.id());
            let mut chain = vec![*pointer, access, *var];
            chain.extend_from_slice(indices);
            if class == SC_INPUT {
                out.push(Inst::new(op::LOAD, vec![*ty, value, *leaf]));
                out.push(Inst::new(op::ACCESS_CHAIN, chain));
                out.push(Inst::new(op::STORE, vec![access, value]));
            } else {
                out.push(Inst::new(op::ACCESS_CHAIN, chain));
                out.push(Inst::new(op::LOAD, vec![*ty, value, access]));
                out.push(Inst::new(op::STORE, vec![*leaf, value]));
            }
        }
        out
    };
    let Some(start) = m
        .insts
        .iter()
        .position(|i| i.op == op::FUNCTION && i.args[1] == function)
    else {
        return;
    };
    let end = start + m.insts[start..].iter().position(|i| i.op == op::FUNCTION_END).unwrap_or(0);
    let returns: Vec<usize> = (start..end).filter(|&i| m.insts[i].op == op::RETURN).collect();
    for &at in returns.iter().rev() {
        let out = copy(m, SC_OUTPUT);
        m.insts.splice(at..at, out);
    }
    let mut at = start + m.insts[start..].iter().position(|i| i.op == op::LABEL).unwrap_or(0) + 1;
    // Function variables must come first in the entry block.
    while m.insts[at].op == op::VARIABLE {
        at += 1;
    }
    let input = copy(m, SC_INPUT);
    m.insts.splice(at..at, input);
}

/// Gives each output of `producer` the interpolation of the consumer input at its location.
pub fn match_interpolation(producer: &mut Module, consumer: &Module) {
    let info = Info::collect(consumer);
    let wanted: HashMap<u32, Vec<u32>> = info
        .variables
        .iter()
        .filter(|&&(var, _, class)| class == SC_INPUT && info.decoration(var, dec::BUILTIN).is_none())
        .filter_map(|&(var, _, _)| {
            let flags = INTERPOLATION
                .iter()
                .copied()
                .filter(|&d| info.decoration(var, d).is_some())
                .collect();
            Some((info.decoration(var, dec::LOCATION)?, flags))
        })
        .collect();
    let info = Info::collect(producer);
    for &(var, _, class) in &info.variables {
        if class != SC_OUTPUT || info.decoration(var, dec::BUILTIN).is_some() {
            continue;
        }
        let Some(flags) = info.decoration(var, dec::LOCATION).and_then(|l| wanted.get(&l)) else {
            continue;
        };
        producer.remove_decorations(var, &INTERPOLATION);
        for &flag in flags {
            producer.add_flag(var, flag);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Samplers passed to functions. naga only infers comparison sampling for global samplers, so
// each function taking a sampler is cloned per combination of actual sampler arguments.
// Arguments can only be uniforms, so this is always possible.

/// Where the value of a sampler argument comes from.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum SamplerArgument {
    Global(u32),
    Element { array: u32, index: u32, pointer_type: u32 },
}

/// Index of an instruction's result operand, if it has one.
fn result_position(opcode: u16) -> Option<usize> {
    match opcode {
        8 | 56 | 62 | 63 | 99 | 218 | 219 | 224 | 225 | 228 | 246 | 247 | 249 | 250 | 251 | 252 | 253 | 254
        | 255 | 317 | 4416 | 5380 => None,
        op::LABEL => Some(0),
        _ => Some(1),
    }
}

/// Positions of the operands that refer to ids (literals excluded).
fn id_operands(inst: &Inst) -> Vec<usize> {
    let n = inst.args.len();
    let all = |from: usize| (from..n).collect::<Vec<_>>();
    // Image operands: a literal mask followed by ids.
    let image = |mask: usize| {
        let mut v: Vec<usize> = (2..mask.min(n)).collect();
        v.extend(mask + 1..n);
        v
    };
    match inst.op {
        8 | 317 => Vec::new(),
        62 | 63 => vec![0, 1],
        99 => {
            let mut v = vec![0, 1, 2];
            v.extend(4..n);
            v
        }
        246 => vec![0, 1],
        247 => vec![0],
        249 | 252 | 253 | 254 | 255 => all(0),
        250 => vec![0, 1, 2],
        251 => {
            let mut v = vec![0, 1];
            v.extend((3..n).step_by(2));
            v
        }
        op::LABEL => vec![0],
        12 => {
            let mut v = vec![1, 2];
            v.extend(4..n);
            v
        }
        59 => (1..n).filter(|&i| i != 2).collect(),
        61 => vec![1, 2],
        68 | 81 => vec![1, 2],
        79 | 82 => vec![1, 2, 3],
        87 | 88 | 91 | 92 | 95 | 98 => {
            let mut v = vec![1];
            v.extend(image(4));
            v
        }
        89 | 90 | 93 | 94 | 96 | 97 => {
            let mut v = vec![1];
            v.extend(image(5));
            v
        }
        56 => Vec::new(),
        _ => all(1),
    }
}

struct Specializer {
    /// Instructions of the functions that take samplers, by function id.
    templates: HashMap<u32, Vec<Inst>>,
    sampler_types: HashSet<u32>,
    global_samplers: HashSet<u32>,
    /// Decorations to copy onto cloned ids.
    decorations: Vec<Inst>,
    clones: HashMap<(u32, Vec<SamplerArgument>), u32>,
    functions: Vec<Vec<Inst>>,
    new_decorations: Vec<Inst>,
}

impl Specializer {
    /// Redirects calls of templates in `body` to specialized clones.
    fn rewrite_calls(&mut self, m: &mut Module, info: &Info, body: &mut [Inst]) -> Result<(), String> {
        // Access chains into sampler arrays made by this function.
        let chains: HashMap<u32, (u32, u32, u32)> = body
            .iter()
            .filter(|i| matches!(i.op, op::ACCESS_CHAIN | op::IN_BOUNDS_ACCESS_CHAIN) && i.args.len() == 4)
            .map(|i| (i.args[1], (i.args[2], i.args[3], i.args[0])))
            .collect();
        for k in 0..body.len() {
            if body[k].op != op::FUNCTION_CALL || !self.templates.contains_key(&body[k].args[2]) {
                continue;
            }
            let callee = body[k].args[2];
            let parameter_types: Vec<u32> = self.templates[&callee]
                .iter()
                .filter(|i| i.op == op::FUNCTION_PARAMETER)
                .map(|i| i.args[0])
                .collect();
            let mut samplers = Vec::new();
            let mut others = Vec::new();
            for (&argument, ty) in body[k].args[3..].iter().zip(&parameter_types) {
                if !self.sampler_types.contains(ty) {
                    others.push(argument);
                } else if self.global_samplers.contains(&argument) {
                    samplers.push(SamplerArgument::Global(argument));
                } else if let Some(&(array, index, pointer_type)) = chains.get(&argument) {
                    if !self.global_samplers.contains(&array) || !info.constants.contains_key(&index) {
                        return Err("sampler arrays can only be indexed with constant expressions".into());
                    }
                    samplers.push(SamplerArgument::Element {
                        array,
                        index,
                        pointer_type,
                    });
                } else {
                    return Err("unsupported sampler argument".into());
                }
            }
            let clone = self.clone_function(m, info, callee, samplers)?;
            let call = &mut body[k];
            call.args.truncate(2);
            call.args.push(clone);
            call.args.extend(others);
        }
        Ok(())
    }

    fn clone_function(
        &mut self,
        m: &mut Module,
        info: &Info,
        function: u32,
        samplers: Vec<SamplerArgument>,
    ) -> Result<u32, String> {
        if let Some(&id) = self.clones.get(&(function, samplers.clone())) {
            return Ok(id);
        }
        let template = self.templates[&function].clone();
        let mut ids: HashMap<u32, u32> = HashMap::new();
        let mut chains = Vec::new();
        let mut parameter_types = Vec::new();
        let mut arguments = samplers.iter();
        for inst in &template {
            if inst.op == op::FUNCTION_PARAMETER && self.sampler_types.contains(&inst.args[0]) {
                match arguments.next().copied() {
                    Some(SamplerArgument::Global(var)) => {
                        ids.insert(inst.args[1], var);
                    }
                    Some(SamplerArgument::Element {
                        array,
                        index,
                        pointer_type,
                    }) => {
                        let id = m.id();
                        ids.insert(inst.args[1], id);
                        chains.push(Inst::new(op::ACCESS_CHAIN, vec![pointer_type, id, array, index]));
                    }
                    None => return Err("missing sampler argument".into()),
                }
                continue;
            }
            if inst.op == op::FUNCTION_PARAMETER {
                parameter_types.push(inst.args[0]);
            }
            if let Some(at) = result_position(inst.op) {
                let fresh = m.id();
                ids.insert(inst.args[at], fresh);
            }
        }
        let id = ids[&function];
        let return_type = template[0].args[0];
        let mut signature = vec![return_type];
        signature.extend(&parameter_types);
        let function_type = m.type_id(op::TYPE_FUNCTION, &signature);
        let mut body: Vec<Inst> = template
            .into_iter()
            .filter(|i| !(i.op == op::FUNCTION_PARAMETER && self.sampler_types.contains(&i.args[0])))
            .map(|mut inst| {
                if inst.op == op::FUNCTION {
                    inst.args[1] = id;
                    inst.args[3] = function_type;
                    return inst;
                }
                let mut positions = id_operands(&inst);
                positions.extend(result_position(inst.op));
                positions.sort_unstable();
                positions.dedup();
                for at in positions {
                    if let Some(&new) = inst.args.get(at).and_then(|a| ids.get(a)) {
                        inst.args[at] = new;
                    }
                }
                inst
            })
            .collect();
        if !chains.is_empty() {
            let mut at = body.iter().position(|i| i.op == op::LABEL).unwrap_or(0) + 1;
            while body.get(at).is_some_and(|i| i.op == op::VARIABLE) {
                at += 1;
            }
            body.splice(at..at, chains);
        }
        for decoration in &self.decorations {
            if let Some(&new) = ids.get(&decoration.args[0]) {
                let mut copy = decoration.clone();
                copy.args[0] = new;
                self.new_decorations.push(copy);
            }
        }
        self.clones.insert((function, samplers), id);
        // Calls inside the clone can now be resolved.
        self.rewrite_calls(m, info, &mut body)?;
        self.functions.push(body);
        Ok(id)
    }
}

fn specialize_sampler_parameters(m: &mut Module, sampler_types: &HashMap<u32, (u32, Option<u32>)>) -> Result<(), String> {
    let info = Info::collect(m);
    let start = m.insts.iter().position(|i| i.op == op::FUNCTION).unwrap_or(m.insts.len());
    let mut functions: Vec<Vec<Inst>> = Vec::new();
    for inst in m.insts.split_off(start) {
        if inst.op == op::FUNCTION || functions.is_empty() {
            functions.push(Vec::new());
        }
        functions.last_mut().expect("pushed").push(inst);
    }
    let takes_sampler = |f: &[Inst]| {
        f.iter()
            .any(|i| i.op == op::FUNCTION_PARAMETER && sampler_types.contains_key(&i.args[0]))
    };
    let (templates, mut kept): (Vec<_>, Vec<_>) = functions.into_iter().partition(|f| takes_sampler(f));
    if templates.is_empty() {
        m.insts.extend(kept.into_iter().flatten());
        return Ok(());
    }
    let removed: HashSet<u32> = templates
        .iter()
        .flatten()
        .filter_map(|i| result_position(i.op).map(|at| i.args[at]))
        .collect();
    let mut specializer = Specializer {
        templates: templates.into_iter().map(|f| (f[0].args[1], f)).collect(),
        sampler_types: sampler_types.keys().copied().collect(),
        global_samplers: info
            .variables
            .iter()
            .filter(|(_, ptr, _)| {
                matches!(info.types.get(&info.pointee(*ptr)), Some(Type::SampledImage { .. } | Type::Array { .. }))
            })
            .map(|v| v.0)
            .collect(),
        decorations: m
            .insts
            .iter()
            .filter(|i| i.op == op::DECORATE && removed.contains(&i.args[0]))
            .cloned()
            .collect(),
        clones: HashMap::new(),
        functions: Vec::new(),
        new_decorations: Vec::new(),
    };
    for body in &mut kept {
        specializer.rewrite_calls(m, &info, body)?;
    }
    // Drop the templates' names and decorations along with the templates.
    m.insts
        .retain(|i| !(matches!(i.op, op::NAME | op::DECORATE) && removed.contains(&i.args[0])));
    for decoration in std::mem::take(&mut specializer.new_decorations) {
        m.add_annotation(decoration);
    }
    m.insts.extend(kept.into_iter().flatten());
    m.insts.extend(std::mem::take(&mut specializer.functions).into_iter().flatten());
    // Function types mentioning samplers have no users left.
    m.insts.retain(|i| {
        !(i.op == op::TYPE_FUNCTION && i.args[2..].iter().any(|p| sampler_types.contains_key(p)))
    });
    Ok(())
}
