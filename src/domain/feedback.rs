//! Provider-neutral request feedback. Evidence stays separate from the operator summary.

use serde::Serialize;

use crate::repository::RequestRepository;

#[derive(Debug)]
pub(crate) struct FeedbackTarget {
    pub(crate) repository: RequestRepository,
    pub(crate) number: u64,
    pub(crate) head_sha: String,
}

impl FeedbackTarget {
    /// Prefers a unique head match, then a unique association for an older commit.
    pub(crate) fn select(mut candidates: Vec<Self>, sha: &str) -> Result<Self, String> {
        candidates.sort_by_key(Self::url);
        candidates.dedup_by(|a, b| a.number == b.number && a.repository == b.repository);
        if candidates.iter().any(|candidate| candidate.head_sha == sha) {
            candidates.retain(|candidate| candidate.head_sha == sha);
        }
        match candidates.len() {
            1 => Ok(candidates.remove(0)),
            0 => Err(format!(
                "No pull or merge request found for {sha}. Is that commit published?"
            )),
            _ => Err(format!(
                "Multiple requests match {sha}: {}",
                candidates
                    .iter()
                    .map(Self::url)
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }

    pub(crate) fn url(&self) -> String {
        self.repository.request_url(self.number)
    }
}

pub(crate) struct RequestFeedback {
    pub(crate) target: FeedbackTarget,
    pub(crate) pipelines: Vec<FeedbackPipeline>,
    pub(crate) review: Option<FeedbackReview>,
    pub(crate) warnings: Vec<String>,
}

impl RequestFeedback {
    pub(crate) fn new(target: FeedbackTarget) -> Self {
        Self {
            target,
            pipelines: Vec::new(),
            review: None,
            warnings: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FeedbackPipelineKind {
    CommitPipeline,
    MergeTrain,
    MergeResult,
    MergeRequestPipeline,
    CommitChecks,
}

impl FeedbackPipelineKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::CommitPipeline => "Commit pipeline",
            Self::MergeTrain => "Merge train",
            Self::MergeResult => "Merge result",
            Self::MergeRequestPipeline => "Merge request pipeline",
            Self::CommitChecks => "Commit checks",
        }
    }
}

pub(crate) struct FeedbackPipeline {
    pub(crate) kind: FeedbackPipelineKind,
    pub(crate) url: String,
    pub(crate) sha: String,
    pub(crate) status: String,
    pub(crate) jobs: Vec<FeedbackJob>,
}

pub(crate) struct FeedbackJob {
    pub(crate) name: String,
    pub(crate) display_name: Option<String>,
    pub(crate) url: Option<String>,
    pub(crate) evidence: Option<FeedbackEvidence>,
    pub(crate) log_unavailable: bool,
}

pub(crate) struct FeedbackReview {
    pub(crate) unresolved_threads: usize,
    pub(crate) changes_requested: usize,
    pub(crate) evidence: Option<FeedbackEvidence>,
}

/// An in-memory file with a generated name, never a path supplied by the forge.
pub(crate) struct FeedbackEvidence {
    pub(crate) name: String,
    pub(crate) bytes: Vec<u8>,
    pub(crate) truncated: bool,
}

pub(crate) const MAX_FEEDBACK_LOGS: usize = 12;
const MAX_EVIDENCE_BYTES: usize = 2 * 1024 * 1024;

impl FeedbackEvidence {
    pub(crate) fn new(name: String) -> Self {
        Self {
            name,
            bytes: Vec::new(),
            truncated: false,
        }
    }

    pub(crate) fn text(name: String, text: String) -> Self {
        let mut file = Self::new(name);
        file.append(text.as_bytes());
        file
    }

    /// Appends up to the per-file cap. Returns false when no more input is needed.
    pub(crate) fn append(&mut self, bytes: &[u8]) -> bool {
        let length = bytes.len().min(MAX_EVIDENCE_BYTES - self.bytes.len());
        self.bytes.extend_from_slice(&bytes[..length]);
        self.truncated |= length < bytes.len();
        !self.truncated
    }
}

#[cfg(test)]
#[path = "tests/feedback.rs"]
mod tests;
