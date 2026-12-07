(define levels '(("INFO" . "info") ("WARN" . "warn") ("ERR" . "error")))
(define services '(("http-api" . "web") ("worker-api" . "jobs")))

(define (run n items)
  (let loop ((rest items) (out '()))
    (if (null? rest)
        (reverse out)
        (let* ((row (car rest))
               (service (car row))
               (level (assoc (car (cdr row)) levels))
               (text (car (cdr (cdr row))))
               (region (cdr (cdr (cdr row)))))
          (if level
              (let ((alias (assoc service services)))
                (loop (cdr rest)
                      (cons (list
                              (if alias (cdr alias) service)
                              (cdr level)
                              (if (or (null? region) (string=? (car region) ""))
                                  "unknown"
                                  (car region))
                              (if (and (>= (string-length text) 6)
                                       (string=? (substring text 0 6) "token="))
                                  "[redacted]"
                                  text))
                            out)))
              (loop (cdr rest) out))))))
