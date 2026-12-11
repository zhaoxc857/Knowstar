export interface MindmapNode {
  id?: string;
  label: string;
  note?: string;
  color?: string;
  collapsed?: boolean;
  children?: MindmapNode[];
}

export interface MindmapData {
  title: string;
  subtitle?: string;
  lang?: string;
  root: MindmapNode;
}

export const MINDMAP_SAMPLE: MindmapData = {
  title: "操作系统核心知识体系思维导图",
  subtitle: "支持点击节点折叠/展开分支、滚轮/按钮缩放、拖拽平移与详情查看",
  root: {
    id: "os-root",
    label: "现代操作系统",
    note: "管理计算机硬件资源并为应用程序提供抽象运行环境。",
    children: [
      {
        id: "proc",
        label: "进程与线程",
        note: "CPU 资源分配与调度的基本抽象。",
        children: [
          { id: "proc-sched", label: "调度算法", note: "CFS 完全公平调度、MLFQ 多级反馈队列" },
          { id: "proc-sync", label: "同步互斥", note: "互斥锁、信号量、条件变量与死锁四条件" },
        ],
      },
      {
        id: "mem",
        label: "内存管理",
        note: "提供隔离的虚拟地址空间并高效利用物理页帧。",
        children: [
          { id: "mem-paging", label: "多级页表与 TLB", note: "虚拟地址到物理地址的硬件加速转换" },
          { id: "mem-repl", label: "页面置换", note: "LRU、Clock 时钟算法与缺页中断处理" },
        ],
      },
      {
        id: "fs",
        label: "文件系统与 I/O",
        note: "持久化存储组织、目录树与设备驱动抽象。",
        children: [
          { id: "fs-inode", label: "Inode 与日志", note: "ext4 / NTFS 元数据索引与崩溃一致性" },
          { id: "fs-async", label: "异步 I/O 模型", note: "epoll 多路复用与 io_uring 零拷贝环" },
        ],
      },
    ],
  },
};
