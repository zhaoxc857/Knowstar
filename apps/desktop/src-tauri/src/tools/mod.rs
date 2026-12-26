pub mod core;
pub mod learning_tools;
pub mod registry;

pub use core::{
    FetchChunksByIdTool, RagSearchScopeTool, ReadArtifactTool, RecallAgentMemoriesTool,
    SaveAgentMemoryTool,
};
pub use learning_tools::{
    CreateGapFlashcardsTool, CreateMistakeRecordTool, GetKpGroundTruthChunksTool,
    GetKpMasteryAndPrereqsTool, LogScaffoldingSessionTool, QueueVariantDrillTool,
    RecordTeachbackEvidenceTool,
};
pub use registry::{AgentTool, ToolAccess, ToolContext, ToolOutput, ToolRegistry};

pub fn with_learning_tools() -> ToolRegistry {
    ToolRegistry::with_learning_tools()
}
