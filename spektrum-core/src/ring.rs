use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};

pub struct SampleRingProducer {
    prod: HeapProd<f32>,
}

pub struct SampleRingConsumer {
    cons: HeapCons<f32>,
}

unsafe impl Send for SampleRingProducer {}
unsafe impl Send for SampleRingConsumer {}

pub fn sample_ring_pair(capacity: usize) -> (SampleRingProducer, SampleRingConsumer) {
    let rb = HeapRb::<f32>::new(capacity);
    let (p, c) = rb.split();
    (SampleRingProducer { prod: p }, SampleRingConsumer { cons: c })
}

impl SampleRingProducer {
    pub fn push_interleaved(&mut self, samples: &[f32], channels: usize) -> usize {
        if channels == 0 {
            return 0;
        }
        let mut n = 0usize;
        if channels == 1 {
            for &s in samples {
                if self.prod.try_push(s).is_err() {
                    break;
                }
                n += 1;
            }
            return n;
        }
        for chunk in samples.chunks(channels) {
            let mut acc = 0.0f32;
            for &s in chunk {
                acc += s;
            }
            let m = acc / (channels as f32);
            if self.prod.try_push(m).is_err() {
                break;
            }
            n += 1;
        }
        n
    }
}

impl SampleRingConsumer {
    pub fn pop_into(&mut self, dst: &mut [f32]) -> usize {
        self.cons.pop_slice(dst)
    }
    pub fn available(&self) -> usize {
        self.cons.occupied_len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_ring_is_empty() {
        let (_prod, cons) = sample_ring_pair(1024);
        assert_eq!(cons.available(), 0);
    }

    #[test]
    fn push_pop_roundtrip_mono() {
        let (mut prod, mut cons) = sample_ring_pair(1024);
        let input: Vec<f32> = (0..100).map(|i| i as f32).collect();
        let n = prod.push_interleaved(&input, 1);
        assert_eq!(n, 100);
        assert_eq!(cons.available(), 100);
        let mut output = vec![0.0f32; 200];
        let m = cons.pop_into(&mut output);
        assert_eq!(m, 100);
        for i in 0..100 {
            assert!((output[i] - i as f32).abs() < 0.001);
        }
    }

    #[test]
    fn push_interleaved_stereo_downmixes() {
        let (mut prod, mut cons) = sample_ring_pair(1024);
        let input: Vec<f32> = vec![1.0, 3.0, 5.0, 7.0];
        let n = prod.push_interleaved(&input, 2);
        assert_eq!(n, 2);
        let mut output = vec![0.0f32; 10];
        let m = cons.pop_into(&mut output);
        assert_eq!(m, 2);
        assert!((output[0] - 2.0).abs() < 0.001);
        assert!((output[1] - 6.0).abs() < 0.001);
    }

    #[test]
    fn push_interleaved_zero_channels() {
        let (mut prod, cons) = sample_ring_pair(1024);
        let n = prod.push_interleaved(&[1.0, 2.0, 3.0], 0);
        assert_eq!(n, 0);
        assert_eq!(cons.available(), 0);
    }

    #[test]
    fn push_until_full() {
        let (mut prod, cons) = sample_ring_pair(10);
        let input: Vec<f32> = (0..20).map(|i| i as f32).collect();
        let n = prod.push_interleaved(&input, 1);
        assert_eq!(n, 10);
        assert_eq!(cons.available(), 10);
    }

    #[test]
    fn pop_into_empty_ring() {
        let (_prod, mut cons) = sample_ring_pair(1024);
        let mut output = vec![0.0f32; 10];
        let n = cons.pop_into(&mut output);
        assert_eq!(n, 0);
    }
}
