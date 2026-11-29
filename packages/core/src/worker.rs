// The MIT License (MIT)
// Copyright © 2021 Aukbit Ltd.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.
//
//! Runs the (long) payout batch in a separate task, so the block stream loop keeps
//! being polled and the node does not unpin the blocks of the
//! `chainHead_v1_follow` subscription.

use crate::{random_wait, Crunch};
use async_std::task::{self, JoinHandle};
use crunch_error::CrunchError;
use futures::{future::BoxFuture, FutureExt};
use log::{info, warn};
use std::{future::Future, sync::Arc, time};

/// Maximum random delay (seconds) applied before each batch.
const MAX_WAIT_SECS: u64 = 240;

type Run = Box<dyn Fn(Arc<Crunch>) -> BoxFuture<'static, Result<(), CrunchError>> + Send>;

pub struct Worker {
    crunch: Arc<Crunch>,
    run: Run,
    handle: Option<JoinHandle<Result<(), CrunchError>>>,
}

impl Worker {
    /// `run` is invoked once per accepted trigger.
    pub fn new<F, Fut>(crunch: Arc<Crunch>, run: F) -> Self
    where
        F: Fn(Arc<Crunch>) -> Fut + Send + 'static,
        Fut: Future<Output = Result<(), CrunchError>> + Send + 'static,
    {
        Self {
            crunch,
            run: Box::new(move |crunch| run(crunch).boxed()),
            handle: None,
        }
    }

    /// Starts a batch in the background and returns immediately. If a batch is
    /// already pending or running the request is dropped. Returns the error of a
    /// previous batch, if it has failed in the meantime.
    pub fn trigger(&mut self) -> Result<(), CrunchError> {
        self.poll_result()?;
        if self.handle.is_some() {
            warn!("A batch is already pending or running, skipping this trigger");
            return Ok(());
        }
        let batch = (self.run)(self.crunch.clone());
        self.handle = Some(task::spawn(async move {
            let wait = random_wait(MAX_WAIT_SECS);
            info!("Waiting {} seconds before run batch", wait);
            task::sleep(time::Duration::from_secs(wait)).await;
            batch.await
        }));
        Ok(())
    }

    /// Non-blocking check of the current batch. Returns its error if it has
    /// finished with one.
    pub fn poll_result(&mut self) -> Result<(), CrunchError> {
        if let Some(handle) = self.handle.as_mut() {
            if let Some(result) = handle.now_or_never() {
                self.handle = None;
                return result;
            }
        }
        Ok(())
    }

    /// Stops the current batch, if any, at its next await point.
    pub async fn cancel(self) {
        if let Some(handle) = self.handle {
            handle.cancel().await;
        }
    }
}
