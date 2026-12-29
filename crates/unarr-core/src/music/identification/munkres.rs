//! Lidarr's `Munkres`: Robert A. Pilgrim's Munkres (Hungarian) assignment,
//! MIT licensed, ported step for step so that ties fall as the original's.

/// The assignment of rows to columns of minimum total cost.
pub struct Munkres {
    c: Vec<Vec<f64>>,
    m: Vec<Vec<u8>>,
    path: Vec<[usize; 2]>,
    row_cover: Vec<bool>,
    col_cover: Vec<bool>,
    n: usize,
    nrow: usize,
    ncol: usize,
    path_count: usize,
    path_row_0: usize,
    path_col_0: usize,
}

impl Munkres {
    /// `new Munkres(costMatrix)`: the matrix padded square with zeros.
    pub fn new(mut c: Vec<Vec<f64>>) -> Munkres {
        let nrow = c.len();
        let ncol = c.first().map_or(0, Vec::len);
        let n = nrow.max(ncol);
        for row in &mut c {
            row.resize(n, 0.0);
        }
        c.resize_with(n, || vec![0.0; n]);
        Munkres {
            c,
            m: vec![vec![0; n]; n],
            path: vec![[0, 0]; 2 * n + 1],
            row_cover: vec![false; n],
            col_cover: vec![false; n],
            n,
            nrow,
            ncol,
            path_count: 0,
            path_row_0: 0,
            path_col_0: 0,
        }
    }

    /// `Solution`: the starred cells within the original matrix.
    pub fn solution(&self) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        for (r, row) in self.m.iter().enumerate().take(self.nrow) {
            for (c, v) in row.iter().enumerate().take(self.ncol) {
                if *v == 1 {
                    out.push((r, c));
                }
            }
        }
        out
    }

    /// `Run`.
    pub fn run(&mut self) {
        if self.n == 0 {
            return;
        }
        let mut step = 1;
        loop {
            step = match step {
                1 => self.step_one(),
                2 => self.step_two(),
                3 => self.step_three(),
                4 => self.step_four(),
                5 => self.step_five(),
                6 => self.step_six(),
                _ => return,
            };
        }
    }

    fn step_one(&mut self) -> u8 {
        for row in &mut self.c {
            let mut min = row[0];
            for v in row.iter() {
                if *v < min {
                    min = *v;
                }
            }
            for v in row.iter_mut() {
                *v -= min;
            }
        }
        2
    }

    fn step_two(&mut self) -> u8 {
        for r in 0..self.n {
            for c in 0..self.n {
                if self.c[r][c] == 0.0 && !self.row_cover[r] && !self.col_cover[c] {
                    self.m[r][c] = 1;
                    self.row_cover[r] = true;
                    self.col_cover[c] = true;
                }
            }
        }
        self.clear_covers();
        3
    }

    fn step_three(&mut self) -> u8 {
        for r in 0..self.n {
            for c in 0..self.n {
                if self.m[r][c] == 1 {
                    self.col_cover[c] = true;
                }
            }
        }
        let count = self.col_cover.iter().filter(|c| **c).count();
        if count >= self.n {
            7
        } else {
            4
        }
    }

    /// The first uncovered zero, row by row.
    fn find_a_zero(&self) -> Option<(usize, usize)> {
        (0..self.n).filter(|r| !self.row_cover[*r]).find_map(|r| {
            (0..self.n)
                .find(|c| self.c[r][*c] == 0.0 && !self.col_cover[*c])
                .map(|c| (r, c))
        })
    }

    /// The last star of the row, as the original's loop leaves it.
    fn find_star_in_row(&self, row: usize) -> Option<usize> {
        (0..self.n).rev().find(|c| self.m[row][*c] == 1)
    }

    fn step_four(&mut self) -> u8 {
        loop {
            let Some((row, col)) = self.find_a_zero() else {
                return 6;
            };
            self.m[row][col] = 2;
            match self.find_star_in_row(row) {
                Some(star) => {
                    self.row_cover[row] = true;
                    self.col_cover[star] = false;
                }
                None => {
                    self.path_row_0 = row;
                    self.path_col_0 = col;
                    return 5;
                }
            }
        }
    }

    fn find_star_in_col(&self, c: usize) -> Option<usize> {
        (0..self.n).rev().find(|r| self.m[*r][c] == 1)
    }

    /// `find_prime_in_row`: the last prime; the column is left as it was
    /// when the row has none.
    fn find_prime_in_row(&self, r: usize, c: usize) -> usize {
        (0..self.n).rev().find(|j| self.m[r][*j] == 2).unwrap_or(c)
    }

    fn step_five(&mut self) -> u8 {
        self.path_count = 1;
        self.path[0] = [self.path_row_0, self.path_col_0];
        let mut c = 0;
        loop {
            let col = self.path[self.path_count - 1][1];
            let Some(r) = self.find_star_in_col(col) else {
                break;
            };
            self.path_count += 1;
            self.path[self.path_count - 1] = [r, col];
            c = self.find_prime_in_row(r, c);
            self.path_count += 1;
            self.path[self.path_count - 1] = [r, c];
        }
        for p in 0..self.path_count {
            let [r, c] = self.path[p];
            self.m[r][c] = if self.m[r][c] == 1 { 0 } else { 1 };
        }
        self.clear_covers();
        for row in &mut self.m {
            for v in row.iter_mut() {
                if *v == 2 {
                    *v = 0;
                }
            }
        }
        3
    }

    fn step_six(&mut self) -> u8 {
        let mut min = f64::MAX;
        for r in 0..self.n {
            for c in 0..self.n {
                if !self.row_cover[r] && !self.col_cover[c] && min > self.c[r][c] {
                    min = self.c[r][c];
                }
            }
        }
        for r in 0..self.n {
            for c in 0..self.n {
                if self.row_cover[r] {
                    self.c[r][c] += min;
                }
                if !self.col_cover[c] {
                    self.c[r][c] -= min;
                }
            }
        }
        4
    }

    fn clear_covers(&mut self) {
        self.row_cover.iter_mut().for_each(|v| *v = false);
        self.col_cover.iter_mut().for_each(|v| *v = false);
    }
}
