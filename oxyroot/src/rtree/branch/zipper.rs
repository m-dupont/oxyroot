use crate::rtree::branch::Branch;
use crate::rtree::branch::chunks::BranchChunks;
use crate::rtree::branch::tbranch::TBranch;
use log::trace;
use std::marker::PhantomData;

pub(crate) struct ZiperBranches<'a, T> {
    _branches: &'a Vec<Branch>,
    phantom: PhantomData<T>,
    iterators: Vec<Box<dyn Iterator<Item = BranchChunks> + 'a>>,
    output_buffers: Vec<Option<BranchChunks>>,
    current_size: Vec<usize>,
    nb_entries: Vec<i32>,
}

impl<'a, T> ZiperBranches<'a, T> {
    pub(crate) fn new(branches: &'a Vec<Branch>, _nb_entries: u32) -> Self {
        let mut v = Vec::new();
        for branch in branches {
            let tbranch: &TBranch = branch.into();
            let data = tbranch.get_baskets_buffer();
            v.push(data);
        }

        ZiperBranches {
            _branches: branches,
            phantom: Default::default(),
            iterators: v,
            output_buffers: Vec::new(),
            current_size: Default::default(),
            nb_entries: Default::default(),
        }
    }
}

impl<'a, T> ZiperBranches<'a, T> {
    fn fill_output(&mut self) {
        for it_branch in &mut self.iterators {
            if let Some(chunk) = it_branch.next() {
                let n = match chunk {
                    BranchChunks::RegularSized((n, _, _)) => n,
                    BranchChunks::IrregularSized((n, _, _)) => n,
                };

                self.output_buffers.push(Some(chunk));
                self.nb_entries.push(n);
                self.current_size.push(0);
            }
        }
    }

    fn fill_output_one_branch(&mut self, num_branch: usize) {
        trace!("self.fill_output_one_branch, num_branch = {}", num_branch);

        let it_branch = &mut self.iterators[num_branch];
        if let Some(chunk) = it_branch.next() {
            let n = match chunk {
                BranchChunks::RegularSized((n, _, _)) => n,
                BranchChunks::IrregularSized((n, _, _)) => n,
            };

            trace!("n = {}", n);

            self.output_buffers[num_branch] = Some(chunk);
            self.nb_entries[num_branch] = n;
            self.current_size[num_branch] = 0;
        }
    }
}

impl<'a, T> Iterator for ZiperBranches<'a, T> {
    type Item = (u32, i32, Vec<u8>);

    fn next(&mut self) -> Option<Self::Item> {
        if self.output_buffers.is_empty() {
            trace!("self.output_buffers.is_empty()");
            self.fill_output();
        }

        if self.output_buffers.is_empty() {
            return None;
        }

        for b in &self.output_buffers {
            if b.is_none() {
                return None;
            }
        }

        let mut size = 0_usize;
        for par in &self.output_buffers {
            let Some(par) = par else {
                return None;
            };
            let s = match par {
                BranchChunks::RegularSized((_, s, _)) => *s,
                BranchChunks::IrregularSized(_) => {
                    todo!()
                }
            };
            size += s as usize;
        }

        let mut outbuf: Vec<u8> = Vec::with_capacity(size);

        for ib in 0..self.current_size.len() {
            let Some(chunk) = &self.output_buffers[ib] else {
                return None;
            };
            let (chunk_size, buf) = match chunk {
                BranchChunks::RegularSized((_, c, b)) => (c, b),
                BranchChunks::IrregularSized(_) => {
                    todo!()
                }
            };

            let csize = *chunk_size as usize;
            let begin = self.current_size[ib] * csize;
            let end = (self.current_size[ib] + 1) * csize;

            let mut ibuffer = buf[begin..end].to_vec();
            outbuf.append(&mut ibuffer);

            self.current_size[ib] += 1;

            if self.current_size[ib] == self.nb_entries[ib] as usize {
                self.output_buffers[ib] = None;

                self.fill_output_one_branch(ib);
            }
        }

        Some((0, size as i32, outbuf))
    }
}

pub(super) struct TryZiperBranches<'a> {
    iterators: Vec<Box<dyn Iterator<Item = crate::Result<BranchChunks>> + 'a>>,
    output_buffers: Vec<Option<BranchChunks>>,
    current_size: Vec<usize>,
    nb_entries: Vec<i32>,
    stopped: bool,
}

impl<'a> TryZiperBranches<'a> {
    pub(super) fn new(branches: &'a [Branch]) -> Self {
        let iterators = branches
            .iter()
            .map(|branch| branch.try_get_baskets_buffer())
            .collect();
        Self {
            iterators,
            output_buffers: Vec::new(),
            current_size: Vec::new(),
            nb_entries: Vec::new(),
            stopped: false,
        }
    }

    fn fill_output(&mut self) -> crate::Result<()> {
        for it_branch in &mut self.iterators {
            if let Some(chunk) = it_branch.next() {
                let chunk = chunk?;
                let n = match chunk {
                    BranchChunks::RegularSized((n, _, _)) => n,
                    BranchChunks::IrregularSized((n, _, _)) => n,
                };
                self.output_buffers.push(Some(chunk));
                self.nb_entries.push(n);
                self.current_size.push(0);
            }
        }
        Ok(())
    }

    fn fill_output_one_branch(&mut self, num_branch: usize) -> crate::Result<()> {
        let it_branch = &mut self.iterators[num_branch];
        if let Some(chunk) = it_branch.next() {
            let chunk = chunk?;
            let n = match chunk {
                BranchChunks::RegularSized((n, _, _)) => n,
                BranchChunks::IrregularSized((n, _, _)) => n,
            };
            self.output_buffers[num_branch] = Some(chunk);
            self.nb_entries[num_branch] = n;
            self.current_size[num_branch] = 0;
        }
        Ok(())
    }
}

impl Iterator for TryZiperBranches<'_> {
    type Item = crate::Result<(u32, i32, Vec<u8>)>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.stopped {
            return None;
        }

        if self.output_buffers.is_empty()
            && let Err(e) = self.fill_output()
        {
            self.stopped = true;
            return Some(Err(e));
        }

        if self.output_buffers.is_empty() {
            return None;
        }

        for b in &self.output_buffers {
            if b.is_none() {
                return None;
            }
        }

        let mut size = 0_usize;
        for par in &self.output_buffers {
            let Some(par) = par else {
                return None;
            };
            let s = match par {
                BranchChunks::RegularSized((_, s, _)) => *s,
                BranchChunks::IrregularSized(_) => {
                    self.stopped = true;
                    return Some(Err(crate::error::Error::Format(
                        "zipped irregular-sized branches are not supported".to_string(),
                    )));
                }
            };
            let Ok(s_usize) = usize::try_from(s) else {
                self.stopped = true;
                return Some(Err(crate::error::Error::Format(format!(
                    "negative chunk size {s} in zipped branch"
                ))));
            };
            size = match size.checked_add(s_usize) {
                Some(v) => v,
                None => {
                    self.stopped = true;
                    return Some(Err(crate::error::Error::Format(
                        "chunk size overflow in zipped branch".to_string(),
                    )));
                }
            };
        }

        let mut outbuf: Vec<u8> = Vec::with_capacity(size);

        for ib in 0..self.current_size.len() {
            let Some(chunk) = &self.output_buffers[ib] else {
                return None;
            };
            let (chunk_size, buf) = match chunk {
                BranchChunks::RegularSized((_, c, b)) => (*c, b),
                BranchChunks::IrregularSized(_) => {
                    self.stopped = true;
                    return Some(Err(crate::error::Error::Format(
                        "zipped irregular-sized branches are not supported".to_string(),
                    )));
                }
            };

            let Ok(csize) = usize::try_from(chunk_size) else {
                self.stopped = true;
                return Some(Err(crate::error::Error::Format(format!(
                    "negative chunk size {chunk_size} in zipped branch"
                ))));
            };
            let begin = self.current_size[ib] * csize;
            let end = (self.current_size[ib] + 1) * csize;

            let Some(slice) = buf.get(begin..end) else {
                self.stopped = true;
                return Some(Err(crate::error::Error::Format(format!(
                    "zipped branch slice [{begin}..{end}] out of range (buf len {})",
                    buf.len()
                ))));
            };
            outbuf.extend_from_slice(slice);

            self.current_size[ib] += 1;

            if self.current_size[ib] == self.nb_entries[ib] as usize {
                self.output_buffers[ib] = None;
                if let Err(e) = self.fill_output_one_branch(ib) {
                    self.stopped = true;
                    return Some(Err(e));
                }
            }
        }

        Some(Ok((0, size as i32, outbuf)))
    }
}
