(define tenant 0)
(define revision 0)

(define (run n items)
  (if (= n -1)
      (begin
        (set! tenant (car items))
        (set! revision (cadr items))
        0)
      (let ((excess (max 0 (- (cadr items) 8 (modulo tenant 13)))))
        (+ 17 (* tenant 3) (* (car items) (+ 4 (modulo tenant 5)))
           (* (car (cddr items)) 5) (* excess (+ 3 revision)) revision))))
