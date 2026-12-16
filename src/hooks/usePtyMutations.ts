import { useMutation } from "@tanstack/react-query";
import {
  ptyClose,
  ptyCreate,
  ptyResize,
  ptyWrite,
  type PtyCloseRequest,
  type PtyCreateRequest,
  type PtyResizeRequest,
  type PtyWriteRequest,
} from "../ptyApi";

export function usePtyMutations() {
  const { mutateAsync: createPty } = useMutation({
    mutationKey: ["pty", "create"],
    mutationFn: (req: PtyCreateRequest) => ptyCreate(req),
  });

  const { mutateAsync: writePty } = useMutation({
    mutationKey: ["pty", "write"],
    mutationFn: (req: PtyWriteRequest) => ptyWrite(req),
  });

  const { mutateAsync: resizePty } = useMutation({
    mutationKey: ["pty", "resize"],
    mutationFn: (req: PtyResizeRequest) => ptyResize(req),
  });

  const { mutateAsync: closePty } = useMutation({
    mutationKey: ["pty", "close"],
    mutationFn: (req: PtyCloseRequest) => ptyClose(req),
  });

  return {
    createPty,
    writePty,
    resizePty,
    closePty,
  };
}
